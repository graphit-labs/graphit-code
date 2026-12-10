//! Source code: routes served, HTTP/gRPC/GraphQL calls, topic producers and consumers, SQL.
//!
//! Rule tables per language and framework. Each rule names the receiver or annotation it trusts,
//! so a generic `.get("/x")` on an unknown object is not read as a route or a call.

use super::{FileExtract, Lang, Marker, line_of};
use crate::identity;
use crate::model::{Confidence, Item, Kind, Role};
use regex::{Captures, Regex};
use std::collections::BTreeSet;
use std::sync::LazyLock;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid mesh rule")
}

macro_rules! rule {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| re($pattern));
    };
}

struct Ctx<'a> {
    path: &'a str,
    lang: Lang,
    text: &'a str,
    /// Offsets already read as a route, so a client rule does not read them again.
    taken: BTreeSet<usize>,
}

impl Ctx<'_> {
    fn line(&self, offset: usize) -> u32 {
        line_of(self.text, offset)
    }
}

pub(super) fn extract(path: &str, lang: Lang, text: &str, out: &mut FileExtract) {
    let mut ctx = Ctx {
        path,
        lang,
        text,
        taken: BTreeSet::new(),
    };
    routes(&mut ctx, out);
    http_calls(&ctx, out);
    grpc(&ctx, out);
    graphql(&ctx, out);
    topics(&ctx, out);
    sql_in_strings(&ctx, out);
    markers(&ctx, out);
}

// ---------------------------------------------------------------- routes

rule!(
    JS_ROUTER,
    r#"\b(?:app|router|server|fastify|routes?|hono|apiRouter|r)\s*\.\s*(get|post|put|patch|delete|head|options|all)\s*\(\s*['"`](/[^'"`]*)['"`]"#
);
rule!(
    NEST_ROUTE,
    r#"@(Get|Post|Put|Patch|Delete|Head|Options|All)\s*\(\s*(?:['"`]([^'"`]*)['"`])?\s*\)"#
);
rule!(NEST_CONTROLLER, r#"@Controller\s*\(\s*['"`]([^'"`]*)['"`]"#);
rule!(
    PY_METHOD,
    r#"@\w+(?:\.\w+)*\.(get|post|put|patch|delete|head|options)\s*\(\s*f?['"](/[^'"]*)['"]"#
);
rule!(
    PY_ROUTE,
    r#"@\w+(?:\.\w+)*\.(?:route|api_route)\s*\(\s*['"](/[^'"]*)['"](?:[^)]*?methods\s*=\s*\[([^\]]*)\])?"#
);
rule!(
    DJANGO_PATH,
    r#"\b(?:re_)?path\s*\(\s*r?['"]\^?([^'"$]*)\$?['"]"#
);
rule!(
    SPRING_MAPPING,
    r#"@(Get|Post|Put|Patch|Delete|Request)Mapping\b(?:\s*\(([^)]*)\))?"#
);
rule!(QUOTED, r#""([^"]*)""#);
rule!(
    REQUEST_METHOD,
    r"method\s*=\s*\[?\s*(?:RequestMethod\.)?(\w+)"
);
rule!(JAXRS_PATH, r#"@Path\s*\(\s*"([^"]*)"\s*\)"#);
rule!(JAXRS_METHOD, r"@(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\b");
rule!(
    KTOR_ROUTE,
    r#"\b(get|post|put|patch|delete)\s*\(\s*"(/[^"]*)"\s*\)\s*\{"#
);
rule!(CLASS_KEYWORD, r"\b(?:class|interface|object)\s+\w+");
rule!(GO_HANDLE, r#"\.(?:HandleFunc|Handle)\s*\(\s*"([^"]+)""#);
rule!(
    GO_ROUTER,
    r#"\.\s*(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|Any|Get|Post|Put|Patch|Delete|Head|Options)\s*\(\s*"(/[^"]*)""#
);
rule!(AXUM_ROUTE, r#"\.route\s*\(\s*"([^"]+)"\s*,"#);
rule!(
    AXUM_METHOD,
    r"(?:^|[\s.(:,])(get|post|put|patch|delete|head|options|any)\s*\("
);
rule!(
    RUST_ATTR_ROUTE,
    r#"#\[\s*(get|post|put|patch|delete|head|options)\s*\(\s*"([^"]+)""#
);
rule!(ACTIX_RESOURCE, r#"web::resource\s*\(\s*"([^"]+)"\s*\)"#);
rule!(
    ASPNET_ATTR,
    r#"\[Http(Get|Post|Put|Patch|Delete|Head|Options)\s*(?:\(\s*"([^"]*)"\s*\))?\s*\]"#
);
rule!(ASPNET_ROUTE, r#"\[Route\s*\(\s*"([^"]*)"\s*\)\s*\]"#);
rule!(ASPNET_CLASS, r"\bclass\s+(\w+?)(?:Controller)?\b");
rule!(
    ASPNET_MINIMAL,
    r#"\.Map(Get|Post|Put|Patch|Delete)\s*\(\s*"([^"]+)""#
);
rule!(
    RUBY_ROUTE,
    r#"(?m)^\s*(get|post|put|patch|delete)\s+['"]([^'"]+)['"]"#
);
rule!(RAILS_RESOURCES, r"(?m)^\s*resources?\s+:(\w+)");
rule!(
    LARAVEL_ROUTE,
    r#"Route::(get|post|put|patch|delete|any)\s*\(\s*['"]([^'"]+)['"]"#
);
rule!(
    SYMFONY_ROUTE,
    r#"#\[Route\s*\(\s*['"]([^'"]+)['"](?:[^)\]]*?methods\s*:\s*\[([^\]]*)\])?"#
);
rule!(FEIGN_CLIENT, r#"@FeignClient\s*\(([^)]*)\)"#);
rule!(FEIGN_URL, r#"url\s*=\s*"([^"]+)""#);
rule!(
    SPRING_CLASS_PREFIX,
    r#"@RequestMapping\s*\(\s*(?:(?:value|path)\s*=\s*)?\{?\s*"([^"]*)""#
);

fn serve(ctx: &mut Ctx<'_>, out: &mut FileExtract, offset: usize, method: &str, path: &str) {
    ctx.taken.insert(offset);
    let line = ctx.line(offset);
    out.items.push(
        Item::new(Kind::Http, identity::http(method, path), Role::Serves)
            .attribute("method", method.to_ascii_uppercase())
            .attribute("path", identity::http_path(path))
            .confidence(Confidence::High)
            .at(ctx.path, line, line),
    );
}

fn join(prefix: &str, path: &str) -> String {
    let prefix = prefix.trim_matches('/');
    let path = path.trim_matches('/');
    match (prefix.is_empty(), path.is_empty()) {
        (true, _) => format!("/{path}"),
        (false, true) => format!("/{prefix}"),
        (false, false) => format!("/{prefix}/{path}"),
    }
}

/// The class-level prefix: the first match of `rule` before the first class declaration.
fn class_prefix(text: &str, rule: &Regex, group: usize) -> String {
    let class_at = CLASS_KEYWORD.find(text).map_or(text.len(), |m| m.start());
    rule.captures(&text[..class_at])
        .and_then(|c| c.get(group))
        .map(|m| m.as_str().to_owned())
        .unwrap_or_default()
}

fn routes(ctx: &mut Ctx<'_>, out: &mut FileExtract) {
    let text = ctx.text;
    match ctx.lang {
        Lang::JavaScript => {
            for c in JS_ROUTER.captures_iter(text) {
                serve(ctx, out, c.get(0).expect("m").start(), &c[1], &c[2]);
            }
            if text.contains("@Controller") {
                let prefix = NEST_CONTROLLER
                    .captures(text)
                    .map(|c| c[1].to_owned())
                    .unwrap_or_default();
                for c in NEST_ROUTE.captures_iter(text) {
                    let path = join(&prefix, c.get(2).map_or("", |m| m.as_str()));
                    serve(ctx, out, c.get(0).expect("m").start(), &c[1], &path);
                }
            }
        }
        Lang::Python => {
            for c in PY_METHOD.captures_iter(text) {
                serve(ctx, out, c.get(0).expect("m").start(), &c[1], &c[2]);
            }
            for c in PY_ROUTE.captures_iter(text) {
                let offset = c.get(0).expect("m").start();
                let methods: Vec<String> = c
                    .get(2)
                    .map(|m| {
                        m.as_str()
                            .split(',')
                            .map(|s| s.trim().trim_matches(['\'', '"']).to_owned())
                            .filter(|s| !s.is_empty())
                            .collect()
                    })
                    .unwrap_or_else(|| vec!["GET".to_owned()]);
                for method in methods {
                    serve(ctx, out, offset, &method, &c[1]);
                }
            }
            if ctx.path.ends_with("urls.py") {
                for c in DJANGO_PATH.captures_iter(text) {
                    serve(ctx, out, c.get(0).expect("m").start(), "*", &c[1]);
                }
            }
        }
        Lang::Java | Lang::Kotlin | Lang::Scala => {
            if FEIGN_CLIENT.is_match(text) {
                return; // A Feign interface declares calls, read in `http_calls`.
            }
            let prefix = class_prefix(text, &SPRING_CLASS_PREFIX, 1);
            let class_at = CLASS_KEYWORD.find(text).map_or(0, |m| m.start());
            for c in SPRING_MAPPING.captures_iter(text) {
                let whole = c.get(0).expect("m");
                if c[1].eq_ignore_ascii_case("request") && whole.start() < class_at {
                    continue; // Class-level prefix.
                }
                let args = c.get(2).map_or("", |m| m.as_str());
                let path = QUOTED
                    .captures(args)
                    .map_or(String::new(), |q| q[1].to_owned());
                let method = if c[1].eq_ignore_ascii_case("request") {
                    REQUEST_METHOD
                        .captures(args)
                        .map_or("*".to_owned(), |m| m[1].to_owned())
                } else {
                    c[1].to_owned()
                };
                serve(ctx, out, whole.start(), &method, &join(&prefix, &path));
            }
            let jaxrs_prefix = class_prefix(text, &JAXRS_PATH, 1);
            for c in JAXRS_PATH.captures_iter(text) {
                let whole = c.get(0).expect("m");
                if whole.start() < class_at {
                    continue;
                }
                // The HTTP method annotation sits next to @Path, before or after it.
                let window =
                    &text[whole.start().saturating_sub(160)..(whole.end() + 160).min(text.len())];
                let method = JAXRS_METHOD
                    .captures(window)
                    .map_or("*".to_owned(), |m| m[1].to_owned());
                serve(
                    ctx,
                    out,
                    whole.start(),
                    &method,
                    &join(&jaxrs_prefix, &c[1]),
                );
            }
            if ctx.lang == Lang::Kotlin && (text.contains("routing") || text.contains("ktor")) {
                for c in KTOR_ROUTE.captures_iter(text) {
                    serve(ctx, out, c.get(0).expect("m").start(), &c[1], &c[2]);
                }
            }
        }
        Lang::Go => {
            for c in GO_HANDLE.captures_iter(text) {
                let pattern = c[1].trim();
                let (method, path) = match pattern.split_once(' ') {
                    Some((method, path)) => (method, path.trim()),
                    None => ("*", pattern),
                };
                if path.starts_with('/') {
                    serve(ctx, out, c.get(0).expect("m").start(), method, path);
                }
            }
            for c in GO_ROUTER.captures_iter(text) {
                let start = c.get(0).expect("m").start();
                let before = &text[start.saturating_sub(8)..start];
                if before.ends_with("http") || before.ends_with("R()") {
                    continue; // net/http and resty clients.
                }
                serve(ctx, out, start, &c[1], &c[2]);
            }
        }
        Lang::Rust => {
            for c in AXUM_ROUTE.captures_iter(text) {
                let whole = c.get(0).expect("m");
                let rest = &text[whole.end()..];
                let call = &rest[..rest.find("\n\n").unwrap_or(rest.len()).min(400)];
                let call = &call[..matching_paren(call).unwrap_or(call.len())];
                let methods: Vec<String> = AXUM_METHOD
                    .captures_iter(call)
                    .map(|m| m[1].to_owned())
                    .collect();
                if methods.is_empty() {
                    serve(ctx, out, whole.start(), "*", &c[1]);
                }
                for method in methods {
                    serve(ctx, out, whole.start(), &method, &c[1]);
                }
            }
            for c in RUST_ATTR_ROUTE.captures_iter(text) {
                serve(ctx, out, c.get(0).expect("m").start(), &c[1], &c[2]);
            }
            for c in ACTIX_RESOURCE.captures_iter(text) {
                serve(ctx, out, c.get(0).expect("m").start(), "*", &c[1]);
            }
        }
        Lang::CSharp => {
            let class_at = ASPNET_CLASS.find(text).map_or(text.len(), |m| m.start());
            let controller = ASPNET_CLASS
                .captures(text)
                .map(|c| c[1].to_ascii_lowercase())
                .unwrap_or_default();
            let prefix = ASPNET_ROUTE
                .captures(&text[..class_at])
                .map(|c| c[1].replace("[controller]", &controller))
                .unwrap_or_default();
            for c in ASPNET_ATTR.captures_iter(text) {
                let path = join(&prefix, c.get(2).map_or("", |m| m.as_str()));
                serve(ctx, out, c.get(0).expect("m").start(), &c[1], &path);
            }
            for c in ASPNET_MINIMAL.captures_iter(text) {
                serve(ctx, out, c.get(0).expect("m").start(), &c[1], &c[2]);
            }
        }
        Lang::Ruby => {
            let routes_file = ctx.path.ends_with("routes.rb");
            if routes_file || text.contains("Sinatra") {
                for c in RUBY_ROUTE.captures_iter(text) {
                    let path = format!("/{}", c[2].trim_start_matches('/'));
                    serve(ctx, out, c.get(0).expect("m").start(), &c[1], &path);
                }
            }
            if routes_file {
                for c in RAILS_RESOURCES.captures_iter(text) {
                    let offset = c.get(0).expect("m").start();
                    let base = format!("/{}", &c[1]);
                    let member = format!("{base}/{{}}");
                    for (method, path) in [
                        ("GET", &base),
                        ("POST", &base),
                        ("GET", &member),
                        ("PATCH", &member),
                        ("PUT", &member),
                        ("DELETE", &member),
                    ] {
                        serve(ctx, out, offset, method, path);
                    }
                }
            }
        }
        Lang::Php => {
            for c in LARAVEL_ROUTE.captures_iter(text) {
                let path = format!("/{}", c[2].trim_start_matches('/'));
                serve(ctx, out, c.get(0).expect("m").start(), &c[1], &path);
            }
            for c in SYMFONY_ROUTE.captures_iter(text) {
                let offset = c.get(0).expect("m").start();
                let methods: Vec<String> = c.get(2).map_or_else(
                    || vec!["*".to_owned()],
                    |m| {
                        m.as_str()
                            .split(',')
                            .map(|s| s.trim().trim_matches(['\'', '"']).to_owned())
                            .filter(|s| !s.is_empty())
                            .collect()
                    },
                );
                for method in methods {
                    serve(ctx, out, offset, &method, &c[1]);
                }
            }
        }
    }
}

/// Byte length up to the parenthesis that closes the call `text` is inside of.
fn matching_paren(text: &str) -> Option<usize> {
    let mut depth = 1i32;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------- HTTP calls

rule!(JS_FETCH, r#"\bfetch\s*\(\s*['"`]([^'"`]+)['"`]"#);
rule!(
    JS_CLIENT,
    r#"\b(?:axios|http|httpClient|this\.http|this\.httpClient|client|api|apiClient|request|got|ky|superagent|\$http)\s*\.\s*(get|post|put|patch|delete|head)\s*(?:<[^>()]*>)?\s*\(\s*['"`]([^'"`]+)['"`]"#
);
rule!(
    JS_AXIOS_CONFIG,
    r#"\baxios\s*\(\s*\{[^}]*?url\s*:\s*['"`]([^'"`]+)['"`]"#
);
rule!(METHOD_FIELD, r#"method\s*:\s*['"`](\w+)['"`]"#);
rule!(
    PY_CLIENT,
    r#"\b(?:requests|httpx|session|client|http|aiohttp|self\.session|self\.client|self\.http)\s*\.\s*(get|post|put|patch|delete|head)\s*\(\s*f?['"]([^'"]+)['"]"#
);
rule!(
    PY_REQUEST,
    r#"\b(?:requests|httpx|session|client)\s*\.\s*request\s*\(\s*['"](\w+)['"]\s*,\s*f?['"]([^'"]+)['"]"#
);
rule!(
    JAVA_REST_TEMPLATE,
    r#"\.(getForObject|getForEntity|postForObject|postForEntity|postForLocation|put|delete|patchForObject)\s*\(\s*"([^"]+)""#
);
rule!(
    JAVA_EXCHANGE,
    r#"\.exchange\s*\(\s*"([^"]+)"\s*,\s*HttpMethod\.(\w+)"#
);
rule!(
    JAVA_WEBCLIENT,
    r#"\.(get|post|put|patch|delete)\s*\(\s*\)\s*\.uri\s*\(\s*"([^"]+)""#
);
rule!(
    JAVA_URL,
    r#"(?:\.url|URI\.create|new\s+URL)\s*\(\s*"(https?://[^"]+)""#
);
rule!(
    GO_HTTP,
    r#"\bhttp\.(Get|Post|Head|PostForm)\s*\(\s*"([^"]+)""#
);
rule!(
    GO_NEW_REQUEST,
    r#"http\.NewRequest(?:WithContext)?\s*\(\s*(?:\w+\s*,\s*)?(?:http\.Method(\w+)|"(\w+)")\s*,\s*"([^"]+)""#
);
rule!(
    GO_RESTY,
    r#"\.R\(\)(?:\s*\.\s*\w+\([^)]*\))*\s*\.\s*(Get|Post|Put|Patch|Delete)\s*\(\s*"([^"]+)""#
);
rule!(
    RUST_CLIENT,
    r#"\b(?:client|http|http_client|reqwest|self\.client|self\.http|self\.http_client|CLIENT|HTTP)\s*(?:\.|::)\s*(get|post|put|patch|delete|head)\s*\(\s*(?:&?format!\s*\(\s*)?"([^"]+)""#
);
rule!(
    CS_CLIENT,
    r#"\.(Get|Post|Put|Patch|Delete)(?:FromJson|AsJson|String|Stream|ByteArray)?Async\s*(?:<[^>()]*>)?\s*\(\s*\$?@?"([^"]+)""#
);
rule!(
    RUBY_CLIENT,
    r#"\b(?:Net::HTTP|HTTParty|Faraday|RestClient|HTTP|conn|connection|client)\s*\.\s*(get|post|put|patch|delete)\s*\(?\s*['"]([^'"]+)['"]"#
);
rule!(
    PHP_CLIENT,
    r#"(?:Http::(?:\w+\([^)]*\)\s*->\s*)*|\$\w+\s*->\s*)(get|post|put|patch|delete)\s*\(\s*['"]([^'"]+)['"]"#
);
rule!(
    PHP_GUZZLE_REQUEST,
    r#"\$\w+\s*->\s*request\s*\(\s*['"](\w+)['"]\s*,\s*['"]([^'"]+)['"]"#
);

/// Drops a leading variable (`${BASE}`, `{base}`, `%s`, `#{x}`) before the first slash.
fn strip_base_variable(url: &str) -> &str {
    if let Some(slash) = url.find('/') {
        let head = &url[..slash];
        if !head.is_empty()
            && !head.contains(':')
            && (head.contains('{') || head.contains('$') || head.contains('%'))
        {
            return &url[slash..];
        }
    }
    url
}

fn call(
    ctx: &Ctx<'_>,
    out: &mut FileExtract,
    offset: usize,
    method: &str,
    url: &str,
    host: Option<&str>,
) {
    if ctx.taken.contains(&offset) {
        return;
    }
    let url = strip_base_variable(url.trim());
    let (url_host, path) = identity::split_url(url);
    if !path.starts_with('/') {
        return;
    }
    let host = url_host
        .as_deref()
        .or(host)
        .filter(|h| !matches!(*h, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]"));
    let line = ctx.line(offset);
    let mut item = Item::new(Kind::Http, identity::http(method, &path), Role::Calls)
        .attribute("method", method.to_ascii_uppercase())
        .attribute("path", identity::http_path(&path))
        .confidence(if host.is_some() {
            Confidence::High
        } else {
            Confidence::Medium
        })
        .at(ctx.path, line, line);
    if let Some(host) = host {
        item = item.attribute("host", host);
    }
    if url.contains("://") {
        item = item.attribute("url", url);
    }
    out.items.push(item);
}

fn each(rule: &Regex, text: &str, mut f: impl FnMut(usize, &Captures<'_>)) {
    for c in rule.captures_iter(text) {
        f(c.get(0).expect("m").start(), &c);
    }
}

fn http_calls(ctx: &Ctx<'_>, out: &mut FileExtract) {
    let text = ctx.text;
    match ctx.lang {
        Lang::JavaScript => {
            each(&JS_FETCH, text, |offset, c| {
                let window = &text[offset..(offset + 240).min(text.len())];
                let method = METHOD_FIELD
                    .captures(window)
                    .map_or("GET".to_owned(), |m| m[1].to_owned());
                call(ctx, out, offset, &method, &c[1], None);
            });
            each(&JS_CLIENT, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
            each(&JS_AXIOS_CONFIG, text, |offset, c| {
                let whole = c.get(0).expect("m").as_str();
                let method = METHOD_FIELD
                    .captures(whole)
                    .map_or("GET".to_owned(), |m| m[1].to_owned());
                call(ctx, out, offset, &method, &c[1], None);
            });
        }
        Lang::Python => {
            each(&PY_CLIENT, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
            each(&PY_REQUEST, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
        }
        Lang::Java | Lang::Kotlin | Lang::Scala => {
            if let Some(feign) = FEIGN_CLIENT.captures(text) {
                let args = &feign[1];
                let host = QUOTED.captures(args).map(|q| q[1].to_ascii_lowercase());
                let url_host = FEIGN_URL
                    .captures(args)
                    .and_then(|u| identity::split_url(&u[1]).0);
                let host = url_host.or(host);
                for c in SPRING_MAPPING.captures_iter(text) {
                    let whole = c.get(0).expect("m");
                    let args = c.get(2).map_or("", |m| m.as_str());
                    let path = QUOTED
                        .captures(args)
                        .map_or(String::new(), |q| q[1].to_owned());
                    let method = if c[1].eq_ignore_ascii_case("request") {
                        REQUEST_METHOD
                            .captures(args)
                            .map_or("*".to_owned(), |m| m[1].to_owned())
                    } else {
                        c[1].to_owned()
                    };
                    call(
                        ctx,
                        out,
                        whole.start(),
                        &method,
                        &join("", &path),
                        host.as_deref(),
                    );
                }
            }
            each(&JAVA_REST_TEMPLATE, text, |offset, c| {
                let method = match &c[1] {
                    name if name.starts_with("get") => "GET",
                    name if name.starts_with("post") => "POST",
                    name if name.starts_with("patch") => "PATCH",
                    "put" => "PUT",
                    _ => "DELETE",
                };
                call(ctx, out, offset, method, &c[2], None);
            });
            each(&JAVA_EXCHANGE, text, |offset, c| {
                call(ctx, out, offset, &c[2], &c[1], None)
            });
            each(&JAVA_WEBCLIENT, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
            each(&JAVA_URL, text, |offset, c| {
                call(ctx, out, offset, "*", &c[1], None)
            });
        }
        Lang::Go => {
            each(&GO_HTTP, text, |offset, c| {
                let method = if c[1].starts_with("Post") {
                    "POST"
                } else {
                    &c[1]
                };
                call(ctx, out, offset, method, &c[2], None);
            });
            each(&GO_NEW_REQUEST, text, |offset, c| {
                let method = c.get(1).or(c.get(2)).map_or("*", |m| m.as_str());
                call(ctx, out, offset, method, &c[3], None);
            });
            each(&GO_RESTY, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
        }
        Lang::Rust => {
            each(&RUST_CLIENT, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
        }
        Lang::CSharp => {
            each(&CS_CLIENT, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
        }
        Lang::Ruby => {
            each(&RUBY_CLIENT, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
        }
        Lang::Php => {
            each(&PHP_CLIENT, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
            each(&PHP_GUZZLE_REQUEST, text, |offset, c| {
                call(ctx, out, offset, &c[1], &c[2], None)
            });
        }
    }
}

// ---------------------------------------------------------------- gRPC

rule!(GRPC_GO_SERVER, r"\bRegister(\w+)Server\s*\(");
rule!(GRPC_GO_CLIENT, r"\bNew(\w+)Client\s*\(");
rule!(GRPC_JAVA_SERVER, r"extends\s+(\w+)Grpc\s*\.\s*\w+ImplBase");
rule!(
    GRPC_JAVA_CLIENT,
    r"\b(\w+)Grpc\s*\.\s*new(?:Blocking|Future)?Stub\s*\("
);
rule!(GRPC_PY_SERVER, r"\badd_(\w+)Servicer_to_server\s*\(");
rule!(GRPC_PY_CLIENT, r"\b(\w+)Stub\s*\(");
rule!(
    GRPC_RUST_SERVER,
    r"\b\w+_server::(\w+)Server\s*::\s*new|\bimpl\s+\w+_server::(\w+)\s+for\b"
);
rule!(GRPC_RUST_CLIENT, r"\b\w+_client::(\w+)Client\b");
rule!(GRPC_CS_SERVER, r":\s*(\w+)\s*\.\s*(\w+)Base\b");
rule!(GRPC_CS_CLIENT, r"\bnew\s+(\w+)\s*\.\s*(\w+)Client\s*\(");
rule!(
    GRPC_NODE_SERVER,
    r"\.addService\s*\(\s*[\w.]*?(\w+)Service\b"
);

fn grpc_item(ctx: &Ctx<'_>, out: &mut FileExtract, offset: usize, service: &str, serves: bool) {
    if service.is_empty() || service == "Http" || service == "Rest" {
        return;
    }
    let line = ctx.line(offset);
    let role = if serves { Role::Serves } else { Role::Calls };
    out.items.push(
        Item::new(Kind::Grpc, format!("{service}/*"), role)
            .attribute("service", service)
            .confidence(Confidence::Medium)
            .at(ctx.path, line, line),
    );
}

fn grpc(ctx: &Ctx<'_>, out: &mut FileExtract) {
    let text = ctx.text;
    if !text.contains("grpc")
        && !text.contains("Grpc")
        && !text.contains("tonic")
        && !text.contains("_pb")
        && !text.contains("pb.")
    {
        return;
    }
    let pairs: Vec<(&Regex, bool)> = match ctx.lang {
        Lang::Go => vec![(&*GRPC_GO_SERVER, true), (&*GRPC_GO_CLIENT, false)],
        lang if lang.jvm() => vec![(&*GRPC_JAVA_SERVER, true), (&*GRPC_JAVA_CLIENT, false)],
        Lang::Python => vec![(&*GRPC_PY_SERVER, true), (&*GRPC_PY_CLIENT, false)],
        Lang::Rust => vec![(&*GRPC_RUST_SERVER, true), (&*GRPC_RUST_CLIENT, false)],
        Lang::CSharp => vec![(&*GRPC_CS_SERVER, true), (&*GRPC_CS_CLIENT, false)],
        Lang::JavaScript => vec![(&*GRPC_NODE_SERVER, true)],
        _ => Vec::new(),
    };
    for (rule, serves) in pairs {
        for c in rule.captures_iter(text) {
            // C# names the service in the first group, others in the last non-empty one.
            let service = if ctx.lang == Lang::CSharp {
                c.get(2).map_or("", |m| m.as_str())
            } else {
                c.iter().skip(1).flatten().last().map_or("", |m| m.as_str())
            };
            grpc_item(ctx, out, c.get(0).expect("m").start(), service, serves);
        }
    }
}

// ---------------------------------------------------------------- GraphQL

rule!(GQL_TEMPLATE, r"(?s)\b(?:gql|graphql)\s*(?:\(\s*)?`([^`]*)`");
rule!(
    GQL_TRIPLE,
    r#"(?s)\b(?:gql|graphql)\s*\(\s*(?:r|f)?"""(.*?)""""#
);
rule!(
    GRAPHQL_SERVER,
    r"ApolloServer|createYoga|graphql-yoga|GraphQLModule|@Resolver\b|\bgraphene\b|\bstrawberry\b|\bariadne\b|async_graphql|\bjuniper\b|gqlgen|graphql-java|HotChocolate|GraphQL::Schema|\bmercurius\b"
);

fn graphql(ctx: &Ctx<'_>, out: &mut FileExtract) {
    let text = ctx.text;
    for rule in [&*GQL_TEMPLATE, &*GQL_TRIPLE] {
        for c in rule.captures_iter(text) {
            let body = c.get(1).expect("group");
            let first_line = line_of(text, body.start());
            super::contracts::graphql_operations(ctx.path, body.as_str(), first_line, out);
        }
    }
    if GRAPHQL_SERVER.is_match(text) {
        out.markers.push(Marker::GraphqlServer);
    }
}

// ---------------------------------------------------------------- topics

rule!(
    T_KAFKA_TEMPLATE,
    r#"(?i)kafkaTemplate\s*\.\s*send\s*\(\s*"([^"]+)""#
);
rule!(
    T_PRODUCER_RECORD,
    r#"new\s+ProducerRecord\s*(?:<[^>]*>)?\s*\(\s*"([^"]+)""#
);
rule!(
    T_PRODUCER_SEND,
    r#"\bproducer\s*\.\s*(?:send|produce|send_and_wait)\s*\(\s*['"]([^'"]+)['"]"#
);
rule!(
    T_KAFKAJS_SEND,
    r#"\.send\s*\(\s*\{\s*topic\s*:\s*['"`]([^'"`]+)['"`]"#
);
rule!(
    T_RDKAFKA_RECORD,
    r#"FutureRecord(?:::<[^>]*>)?::to\s*\(\s*"([^"]+)""#
);
rule!(
    T_SARAMA_MESSAGE,
    r#"ProducerMessage\s*\{[^}]*?Topic\s*:\s*"([^"]+)""#
);
rule!(
    T_KAFKAGO_WRITER,
    r#"kafka\.Writer\s*\{[^}]*?Topic\s*:\s*"([^"]+)""#
);
rule!(
    T_RABBIT_TEMPLATE,
    r#"rabbitTemplate\s*\.\s*convertAndSend\s*\(\s*"([^"]+)""#
);
rule!(
    T_PIKA_PUBLISH,
    r#"basic_publish\s*\([^)]*?routing_key\s*=\s*['"]([^'"]+)['"]"#
);
rule!(
    T_SEND_TO_QUEUE,
    r#"\.sendToQueue\s*\(\s*['"`]([^'"`]+)['"`]"#
);
rule!(T_PUBLISH, r#"\.[pP]ublish\s*\(\s*['"`]([^'"`]+)['"`]"#);
rule!(
    T_PUBSUB_TOPIC,
    r#"\.topic\s*\(\s*['"`]([^'"`]+)['"`]\s*\)\s*\.\s*publish"#
);
rule!(T_SEND_TO, r#"@SendTo\s*\(\s*"([^"]+)""#);
rule!(
    T_STREAM_BRIDGE,
    r#"streamBridge\s*\.\s*send\s*\(\s*"([^"]+)""#
);
rule!(
    T_KAFKA_LISTENER,
    r#"@KafkaListener\s*\([^)]*?topics\s*=\s*\{?\s*"([^"]+)""#
);
rule!(
    T_RABBIT_LISTENER,
    r#"@RabbitListener\s*\([^)]*?queues\s*=\s*\{?\s*"([^"]+)""#
);
rule!(
    T_JMS_LISTENER,
    r#"@JmsListener\s*\([^)]*?destination\s*=\s*"([^"]+)""#
);
rule!(
    T_SUBSCRIBE,
    r#"\.(?:subscribe|Subscribe|SubscribeSync|ChanSubscribe)\s*\(\s*(?:&\s*)?(?:\[\s*|List\.of\s*\(\s*|Arrays\.asList\s*\(\s*|Collections\.singletonList\s*\(\s*|vec!\s*\[\s*)?['"`]([^'"`]+)['"`]"#
);
rule!(
    T_KAFKAJS_SUBSCRIBE,
    r#"\.subscribe\s*\(\s*\{\s*topics?\s*:\s*\[?\s*['"`]([^'"`]+)['"`]"#
);
rule!(
    T_KAFKA_CONSUMER,
    r#"\bKafkaConsumer\s*\(\s*['"]([^'"]+)['"]"#
);
rule!(
    T_KAFKAGO_READER,
    r#"kafka\.ReaderConfig\s*\{[^}]*?Topic\s*:\s*"([^"]+)""#
);
rule!(
    T_CONSUME,
    r#"\.(?:basic_consume|consume)\s*\(\s*(?:queue\s*=\s*)?['"`]([^'"`]+)['"`]"#
);
rule!(
    T_QUEUE_SUBSCRIBE,
    r#"\.(?:queueSubscribe|QueueSubscribe)\s*\(\s*['"`]([^'"`]+)['"`]"#
);
rule!(T_SQS_URL, r#"QueueUrl\s*[:=]\s*['"`]([^'"`]+)['"`]"#);

fn broker_of(text: &str) -> &'static str {
    let lower = text.to_ascii_lowercase();
    if lower.contains("kafka") || lower.contains("sarama") {
        "kafka"
    } else if lower.contains("amqp")
        || lower.contains("rabbit")
        || lower.contains("pika")
        || lower.contains("bunny")
    {
        "rabbitmq"
    } else if lower.contains("nats") {
        "nats"
    } else if lower.contains("sqs") {
        "sqs"
    } else if lower.contains("pubsub") {
        "pubsub"
    } else if lower.contains("redis") {
        "redis"
    } else {
        "topic"
    }
}

fn topics(ctx: &Ctx<'_>, out: &mut FileExtract) {
    let text = ctx.text;
    let broker = broker_of(text);
    let mut seen = BTreeSet::new();
    let mut push =
        |offset: usize, name: &str, publishes: bool, broker: &str, out: &mut FileExtract| {
            let name = name.trim();
            if name.is_empty()
                || name.contains(['{', '$', '%', '#', ' '])
                || !seen.insert((offset, publishes))
            {
                return;
            }
            let line = ctx.line(offset);
            let role = if publishes {
                Role::Publishes
            } else {
                Role::Subscribes
            };
            out.items.push(
                Item::new(Kind::Topic, identity::topic(broker, name), role)
                    .attribute("broker", broker)
                    .attribute("topic", name)
                    .confidence(Confidence::Medium)
                    .at(ctx.path, line, line),
            );
        };
    let publishers: [&Regex; 11] = [
        &T_KAFKA_TEMPLATE,
        &T_PRODUCER_RECORD,
        &T_PRODUCER_SEND,
        &T_KAFKAJS_SEND,
        &T_RDKAFKA_RECORD,
        &T_SARAMA_MESSAGE,
        &T_KAFKAGO_WRITER,
        &T_RABBIT_TEMPLATE,
        &T_PIKA_PUBLISH,
        &T_SEND_TO_QUEUE,
        &T_PUBSUB_TOPIC,
    ];
    for rule in publishers {
        each(rule, text, |offset, c| {
            push(offset, &c[1], true, broker, out)
        });
    }
    for rule in [&*T_SEND_TO, &*T_STREAM_BRIDGE] {
        each(rule, text, |offset, c| {
            push(offset, &c[1], true, broker, out)
        });
    }
    // A bare `.publish("x")` is only a message when the file talks to a broker.
    if matches!(broker, "nats" | "redis" | "rabbitmq" | "pubsub") {
        each(&T_PUBLISH, text, |offset, c| {
            push(offset, &c[1], true, broker, out)
        });
        each(&T_QUEUE_SUBSCRIBE, text, |offset, c| {
            push(offset, &c[1], false, broker, out)
        });
    }
    let subscribers: [&Regex; 6] = [
        &T_KAFKA_LISTENER,
        &T_RABBIT_LISTENER,
        &T_JMS_LISTENER,
        &T_KAFKAJS_SUBSCRIBE,
        &T_KAFKA_CONSUMER,
        &T_KAFKAGO_READER,
    ];
    for rule in subscribers {
        each(rule, text, |offset, c| {
            push(offset, &c[1], false, broker, out)
        });
    }
    if broker != "topic" {
        each(&T_SUBSCRIBE, text, |offset, c| {
            push(offset, &c[1], false, broker, out)
        });
        each(&T_CONSUME, text, |offset, c| {
            push(offset, &c[1], false, broker, out)
        });
    }
    if text.contains("QueueUrl") {
        let sends = text.contains("sendMessage") || text.contains("SendMessage");
        let receives = text.contains("receiveMessage") || text.contains("ReceiveMessage");
        each(&T_SQS_URL, text, |offset, c| {
            let name = c[1]
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_owned();
            if sends {
                push(offset, &name, true, "sqs", out);
            }
            if receives {
                push(offset, &name, false, "sqs", out);
            }
        });
    }
}

// ---------------------------------------------------------------- SQL

rule!(
    STRING_LITERAL,
    r#"(?s)"""(.*?)"""|'''(.*?)'''|`([^`]*)`|"((?:[^"\\\n]|\\.)*)"|'((?:[^'\\\n]|\\.)*)'"#
);
rule!(
    SQL_STATEMENT,
    r"(?i)\b(?:select\s[\s\S]*?\bfrom\b|insert\s+into\b|update\s+[\w.`\x22\[\]]+\s+set\b|delete\s+from\b|create\s+table\b|merge\s+into\b)"
);
rule!(
    SQL_CREATE,
    r#"(?i)\bcreate\s+table\s+(?:if\s+not\s+exists\s+)?([`"\[\]\w.]+)"#
);
rule!(SQL_READ, r#"(?i)\b(?:from|join)\s+([`"\[\]\w.]+)"#);
rule!(
    SQL_WRITE,
    r#"(?i)\b(?:insert\s+into|update|delete\s+from|merge\s+into)\s+([`"\[\]\w.]+)"#
);
rule!(
    ORM_TABLE,
    r#"@Table\s*\(\s*name\s*=\s*"([^"]+)"|__tablename__\s*=\s*['"]([^'"]+)['"]|\btable_name\s*=\s*"?(\w+)"?|\bdb_table\s*=\s*['"](\w+)['"]|\bself\.table_name\s*=\s*['"](\w+)['"]"#
);
rule!(
    MIGRATION_CREATE,
    r#"\b(?:create_table|createTable|Schema::create|op\.create_table)\s*\(?\s*[:'"]+(\w+)"#
);

fn table_item(
    ctx: &Ctx<'_>,
    out: &mut FileExtract,
    offset: usize,
    table: &str,
    role: Role,
    confidence: Confidence,
) {
    let Some(identity) = identity::table(None, table) else {
        return;
    };
    let line = ctx.line(offset);
    let name = identity.split_once(':').map_or("", |(_, t)| t).to_owned();
    out.items.push(
        Item::new(Kind::Database, identity, role)
            .attribute("table", name)
            .confidence(confidence)
            .at(ctx.path, line, line),
    );
}

/// Reads statements in `sql`, which starts at byte `base` of the file.
fn statements(ctx: &Ctx<'_>, out: &mut FileExtract, sql: &str, base: usize) {
    for c in SQL_CREATE.captures_iter(sql) {
        table_item(
            ctx,
            out,
            base + c.get(0).expect("m").start(),
            &c[1],
            Role::Owns,
            Confidence::High,
        );
    }
    for c in SQL_WRITE.captures_iter(sql) {
        table_item(
            ctx,
            out,
            base + c.get(0).expect("m").start(),
            &c[1],
            Role::Writes,
            Confidence::Medium,
        );
    }
    for c in SQL_READ.captures_iter(sql) {
        table_item(
            ctx,
            out,
            base + c.get(0).expect("m").start(),
            &c[1],
            Role::Reads,
            Confidence::Medium,
        );
    }
}

fn sql_in_strings(ctx: &Ctx<'_>, out: &mut FileExtract) {
    let text = ctx.text;
    for c in STRING_LITERAL.captures_iter(text) {
        let Some(body) = c.iter().skip(1).flatten().next() else {
            continue;
        };
        if SQL_STATEMENT.is_match(body.as_str()) {
            statements(ctx, out, body.as_str(), body.start());
        }
    }
    for c in ORM_TABLE.captures_iter(text) {
        if let Some(table) = c.iter().skip(1).flatten().next() {
            table_item(
                ctx,
                out,
                c.get(0).expect("m").start(),
                table.as_str(),
                Role::Reads,
                Confidence::Low,
            );
        }
    }
    for c in MIGRATION_CREATE.captures_iter(text) {
        table_item(
            ctx,
            out,
            c.get(0).expect("m").start(),
            &c[1],
            Role::Owns,
            Confidence::High,
        );
    }
}

pub(super) fn sql_file(path: &str, text: &str, out: &mut FileExtract) {
    let ctx = Ctx {
        path,
        lang: Lang::Python,
        text,
        taken: BTreeSet::new(),
    };
    statements(&ctx, out, text, 0);
}

// ---------------------------------------------------------------- markers

rule!(
    HTTP_SERVER,
    r"\bexpress\(\)|\bfastify\(|new\s+Koa\b|new\s+Hono\b|@nestjs/|FastAPI\(|Flask\(|django\.urls|@RestController|@Controller\b|axum::|actix_web|rocket::|gin\.(?:Default|New)\(|echo\.New\(|chi\.NewRouter|http\.ListenAndServe|WebApplication\.CreateBuilder|Rails\.application\.routes|Sinatra::|Route::(?:get|post)|io\.ktor"
);

fn markers(ctx: &Ctx<'_>, out: &mut FileExtract) {
    if HTTP_SERVER.is_match(ctx.text)
        || out
            .items
            .iter()
            .any(|i| i.kind == Kind::Http && i.role == Role::Serves)
    {
        out.markers.push(Marker::HttpServer);
    }
    out.markers.sort();
    out.markers.dedup();
}

#[cfg(test)]
mod tests;
