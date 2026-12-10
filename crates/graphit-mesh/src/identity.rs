//! Normalised identities and how a dependency's identity matches an interface's.

use crate::model::Kind;

pub const PARAM: &str = "{}";

/// `GET /orders/{}` from a method (any case, `*` when unknown) and a path template or URL path.
pub fn http(method: &str, path: &str) -> String {
    let method = method.trim().to_ascii_uppercase();
    let method = if method.is_empty() || method == "ALL" || method == "ANY" {
        "*".to_owned()
    } else {
        method
    };
    format!("{method} {}", http_path(path))
}

/// A path template with every parameter written `{}`, without query, fragment or trailing slash.
pub fn http_path(path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let mut segments = Vec::new();
    for segment in path.split('/') {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        segments.push(if is_param(segment) {
            PARAM.to_owned()
        } else {
            segment.to_owned()
        });
    }
    format!("/{}", segments.join("/"))
}

fn is_param(segment: &str) -> bool {
    segment.starts_with(':')
        || segment.starts_with('{')
        || segment.starts_with('<')
        || segment.starts_with('[')
        || segment.starts_with('$')
        || segment.contains("${")
        || segment.contains('{')
        || segment == "*"
        || segment == "**"
        || segment.starts_with('%')
        || segment.starts_with('#')
        || (segment.chars().all(|c| c.is_ascii_digit()))
        || looks_like_uuid(segment)
}

fn looks_like_uuid(segment: &str) -> bool {
    segment.len() == 36
        && segment.chars().filter(|c| *c == '-').count() == 4
        && segment.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Splits an absolute or relative URL into its host (lower case, without port or user) and path.
pub fn split_url(url: &str) -> (Option<String>, String) {
    let url = url.trim();
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .or_else(|| url.strip_prefix("grpc://"))
        .or_else(|| url.strip_prefix("ws://"))
        .or_else(|| url.strip_prefix("wss://"))
        .or_else(|| url.strip_prefix("//"));
    match rest {
        Some(rest) => {
            let (authority, path) = match rest.find('/') {
                Some(index) => (&rest[..index], &rest[index..]),
                None => (rest, "/"),
            };
            let authority = authority.rsplit('@').next().unwrap_or(authority);
            let host = authority
                .split(':')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let host =
                (!host.is_empty() && !host.contains("${") && !host.contains('{')).then_some(host);
            (host, path.to_owned())
        }
        None => (None, url.to_owned()),
    }
}

/// A package identity: `<ecosystem>:<name>`, with names normalised as each ecosystem compares them.
pub fn package(ecosystem: &str, name: &str) -> String {
    let name = name.trim();
    let name = match ecosystem {
        "pypi" => name.to_ascii_lowercase().replace(['_', '.'], "-"),
        "cargo" => name.replace('_', "-"),
        "nuget" | "composer" => name.to_ascii_lowercase(),
        _ => name.to_owned(),
    };
    format!("{ecosystem}:{name}")
}

/// A table identity: `sql:<table>` (lower case, schema and quotes stripped).
pub fn table(engine: Option<&str>, name: &str) -> Option<String> {
    let name = name
        .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']' | '\'' | ';' | ',' | '(' | ')'))
        .rsplit('.')
        .next()?
        .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'))
        .to_ascii_lowercase();
    if name.is_empty()
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || name.chars().all(|c| c.is_ascii_digit())
        || SQL_WORDS.contains(&name.as_str())
    {
        return None;
    }
    Some(format!("{}:{name}", engine.unwrap_or("sql")))
}

const SQL_WORDS: &[&str] = &[
    "select",
    "from",
    "where",
    "set",
    "values",
    "table",
    "into",
    "join",
    "dual",
    "lateral",
    "unnest",
    "only",
    "information_schema",
    "pg_catalog",
    "sqlite_master",
    "the",
    "a",
    "an",
    "this",
    "that",
    "and",
    "or",
    "not",
    "as",
    "on",
    "in",
    "if",
    "exists",
    "using",
    "with",
];

pub fn topic(broker: &str, name: &str) -> String {
    format!("{broker}:{}", name.trim())
}

/// Whether a dependency's identity is satisfied by an interface's identity of the same kind.
pub fn matches(kind: Kind, dependency: &str, interface: &str) -> bool {
    match kind {
        Kind::Http => http_matches(dependency, interface),
        Kind::Grpc => grpc_matches(dependency, interface),
        Kind::Topic => topic_matches(dependency, interface),
        Kind::Graphql | Kind::Package | Kind::Database => dependency == interface,
        // An owner names the server, or one database on it.
        Kind::Resource => {
            dependency == interface
                || dependency
                    .strip_prefix(interface)
                    .is_some_and(|rest| rest.starts_with('/'))
        }
    }
}

/// The identity as the mesh stores it, so the same interface written two ways is one entry.
pub fn normalise(kind: Kind, identity: &str) -> String {
    let identity = identity.trim();
    match kind {
        Kind::Http => match identity.split_once(char::is_whitespace) {
            Some((method, path)) => http(method, path.trim()),
            None => http("*", identity),
        },
        Kind::Database => identity
            .split_once(':')
            .and_then(|(engine, table)| self::table(Some(engine), table))
            .or_else(|| self::table(None, identity))
            .unwrap_or_else(|| identity.to_owned()),
        // A URL, or `engine host[/name]`.
        Kind::Resource => resource_url(identity)
            .or_else(|| {
                let (engine, rest) = identity.split_once(char::is_whitespace)?;
                let rest = rest.trim();
                let (host, name) = rest
                    .split_once('/')
                    .map_or((rest, None), |(h, n)| (h, Some(n)));
                resource(engine, Some(host), name)
            })
            .unwrap_or_else(|| identity.to_ascii_lowercase()),
        _ => identity.to_owned(),
    }
}

/// The host a resource identity uses when it is local to the system that names it: a loopback
/// address, a template placeholder or no host at all.
pub const LOCAL_HOST: &str = "local";

/// The engine names resource identities use, from a URL scheme or product name.
pub fn resource_engine(name: &str) -> Option<&'static str> {
    let name = name.trim().to_ascii_lowercase();
    let name = name.strip_prefix("jdbc:").unwrap_or(&name);
    let name = name.split(['+', ':']).next().unwrap_or(name);
    Some(match name {
        "postgres" | "postgresql" | "pgsql" | "pg" | "cockroachdb" | "cockroach" => "postgres",
        "mysql" | "mysqlx" => "mysql",
        "mariadb" => "mariadb",
        "sqlserver" | "mssql" => "sqlserver",
        "oracle" => "oracle",
        "mongodb" | "mongo" => "mongodb",
        "redis" | "rediss" | "valkey" => "redis",
        "memcached" | "memcache" => "memcached",
        "amqp" | "amqps" | "rabbitmq" => "rabbitmq",
        "kafka" => "kafka",
        "nats" => "nats",
        "elasticsearch" | "elastic" => "elasticsearch",
        "opensearch" => "opensearch",
        "clickhouse" => "clickhouse",
        "cassandra" | "scylla" | "scylladb" => "cassandra",
        "neo4j" | "bolt" => "neo4j",
        "influxdb" | "influx" => "influxdb",
        "couchdb" => "couchdb",
        "s3" | "minio" => "s3",
        "gs" | "gcs" => "gcs",
        "dynamodb" => "dynamodb",
        "sqs" => "sqs",
        "pulsar" => "pulsar",
        _ => return None,
    })
}

/// A resource identity: `<engine>://<host>[/<name>]`, lower case, without user, port, query or
/// credentials. A loopback, placeholder or missing host becomes [`LOCAL_HOST`]. `name` is the
/// database, bucket or index; numeric names (Redis database numbers) are dropped.
pub fn resource(engine: &str, host: Option<&str>, name: Option<&str>) -> Option<String> {
    let engine = resource_engine(engine)?;
    let host = host
        .map(|h| h.trim().trim_matches(['[', ']']).to_ascii_lowercase())
        .filter(|h| !h.is_empty() && !is_local_host(h) && !is_placeholder(h))
        .unwrap_or_else(|| LOCAL_HOST.to_owned());
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    {
        return None;
    }
    let name = name
        .map(|n| n.trim().trim_matches('/').to_ascii_lowercase())
        .filter(|n| {
            !n.is_empty()
                && !is_placeholder(n)
                && !n.chars().all(|c| c.is_ascii_digit())
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        });
    Some(match name {
        Some(name) => format!("{engine}://{host}/{name}"),
        None => format!("{engine}://{host}"),
    })
}

/// A resource identity from a connection URL (`postgres://user:pw@db:5432/orders?ssl=1`,
/// `jdbc:sqlserver://db:1433;databaseName=orders`, `mongodb+srv://a,b/app`, `s3://bucket/key`).
pub fn resource_url(url: &str) -> Option<String> {
    let url = url.trim().trim_matches(['"', '\'', '`']);
    let (scheme, rest) = url.split_once("://")?;
    let engine = resource_engine(scheme)?;
    let (rest, sqlserver_name) = match rest.split_once(';') {
        Some((head, options)) => (
            head,
            options.split(';').find_map(|option| {
                let (key, value) = option.split_once('=')?;
                matches!(
                    key.trim().to_ascii_lowercase().as_str(),
                    "databasename" | "database"
                )
                .then_some(value)
            }),
        ),
        None => (rest, None),
    };
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let first = authority.split(',').next().unwrap_or("");
    let host = match first.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => first.split(':').next().unwrap_or(""),
    };
    // Object stores name the bucket as the host; the key is not part of the identity.
    let name = match engine {
        "s3" | "gcs" => None,
        _ => sqlserver_name.or_else(|| path.split('/').next()),
    };
    resource(engine, Some(host), name)
}

/// Splits a resource identity into its engine, host and optional name.
pub fn resource_parts(identity: &str) -> Option<(&str, &str, Option<&str>)> {
    let (engine, rest) = identity.split_once("://")?;
    Some(match rest.split_once('/') {
        Some((host, name)) => (engine, host, Some(name)),
        None => (engine, rest, None),
    })
}

/// A loopback address, or a one-label host named after a product or role (`db`, `redis`,
/// `kafka`): Compose and examples use those everywhere, so they say nothing about which server.
fn is_local_host(host: &str) -> bool {
    matches!(
        host,
        "localhost" | "127.0.0.1" | "0.0.0.0" | "::1" | "host.docker.internal" | "local"
    ) || host.ends_with(".localhost")
        || (!host.contains('.')
            && (resource_engine(host).is_some() || GENERIC_HOSTS.contains(&host)))
}

const GENERIC_HOSTS: &[&str] = &[
    "db",
    "database",
    "postgresql",
    "pg",
    "mongo",
    "cache",
    "rabbit",
    "mq",
    "broker",
    "queue",
    "zookeeper",
    "es",
    "elastic",
    "search",
    "storage",
    "localstack",
    "sql",
    "sqldb",
];

fn is_placeholder(text: &str) -> bool {
    text.contains('$')
        || text.contains('{')
        || text.contains('%')
        || text.contains('<')
        || text.contains('*')
}

fn http_matches(dependency: &str, interface: &str) -> bool {
    let Some((dm, dp)) = dependency.split_once(' ') else {
        return false;
    };
    let Some((im, ip)) = interface.split_once(' ') else {
        return false;
    };
    if dm != im && dm != "*" && im != "*" {
        return false;
    }
    let ds: Vec<&str> = dp.split('/').filter(|s| !s.is_empty()).collect();
    let is: Vec<&str> = ip.split('/').filter(|s| !s.is_empty()).collect();
    ds.len() == is.len()
        && ds
            .iter()
            .zip(&is)
            .all(|(d, i)| d == i || *d == PARAM || *i == PARAM)
}

fn grpc_matches(dependency: &str, interface: &str) -> bool {
    if dependency == interface {
        return true;
    }
    let (Some((d_service, d_method)), Some((i_service, i_method))) =
        (dependency.split_once('/'), interface.split_once('/'))
    else {
        return false;
    };
    let method_ok = d_method == i_method || i_method == "*" || d_method == "*";
    let service_ok = d_service == i_service
        || (!d_service.contains('.') && i_service.rsplit('.').next() == Some(d_service))
        || (!i_service.contains('.') && d_service.rsplit('.').next() == Some(i_service));
    method_ok && service_ok
}

fn topic_matches(dependency: &str, interface: &str) -> bool {
    let (Some((db, dn)), Some((ib, iname))) =
        (dependency.split_once(':'), interface.split_once(':'))
    else {
        return dependency == interface;
    };
    dn == iname && (db == ib || db == "topic" || ib == "topic")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_paths_normalise_every_parameter_style() {
        for path in [
            "/orders/:id",
            "/orders/{id}",
            "/orders/{id:int}",
            "/orders/<int:id>",
            "/orders/[id]/",
            "/orders/${orderId}",
            "orders/123?x=1",
            "/orders/%s",
        ] {
            assert_eq!(http_path(path), "/orders/{}", "{path}");
        }
        assert_eq!(http("get", "/"), "GET /");
        assert_eq!(http("all", "/x"), "* /x");
    }

    #[test]
    fn urls_split_into_host_and_path() {
        assert_eq!(
            split_url("https://user@Orders-Svc:8080/v1/orders/1?q"),
            (Some("orders-svc".into()), "/v1/orders/1?q".into())
        );
        assert_eq!(split_url("/v1/x"), (None, "/v1/x".into()));
        assert_eq!(split_url("http://${HOST}/x"), (None, "/x".into()));
    }

    #[test]
    fn identities_match_by_kind_rules() {
        assert!(matches(Kind::Http, "GET /orders/{}", "GET /orders/{}"));
        assert!(matches(Kind::Http, "* /orders/7", "GET /orders/{}"));
        assert!(!matches(Kind::Http, "POST /orders/{}", "GET /orders/{}"));
        assert!(!matches(Kind::Http, "GET /orders", "GET /orders/{}"));
        assert!(matches(
            Kind::Grpc,
            "OrderService/*",
            "shop.v1.OrderService/*"
        ));
        assert!(matches(
            Kind::Grpc,
            "shop.v1.OrderService/Get",
            "shop.v1.OrderService/*"
        ));
        assert!(!matches(Kind::Grpc, "Order/*", "shop.v1.OrderService/*"));
        assert!(matches(Kind::Topic, "topic:orders", "kafka:orders"));
        assert!(!matches(Kind::Topic, "nats:orders", "kafka:orders"));
        assert!(matches(Kind::Package, "npm:x", "npm:x"));
    }

    #[test]
    fn tables_drop_schema_quotes_and_keywords() {
        assert_eq!(table(None, "public.\"Orders\""), Some("sql:orders".into()));
        assert_eq!(table(None, "`items`"), Some("sql:items".into()));
        assert_eq!(table(None, "select"), None);
        assert_eq!(table(None, "$1"), None);
        assert_eq!(package("pypi", "Foo_Bar"), "pypi:foo-bar");
    }
}
