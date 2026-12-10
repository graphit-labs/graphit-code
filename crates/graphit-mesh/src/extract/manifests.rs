//! Package manifests and lockfiles: what a system publishes and which packages it links.

use super::{FileExtract, line_containing};
use crate::identity::package;
use crate::model::{Confidence, Item, Kind, Role};
use quick_xml::events::Event;
use regex::Regex;
use std::sync::LazyLock;
use toml_edit::{DocumentMut, Item as TomlItem};

pub(super) fn is_manifest(name: &str) -> bool {
    matches!(
        name,
        "cargo.toml"
            | "cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "go.mod"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
            | "settings.gradle"
            | "settings.gradle.kts"
            | "pyproject.toml"
            | "composer.json"
            | "gemfile"
    ) || name.ends_with(".csproj")
        || name.ends_with(".gemspec")
        || (name.starts_with("requirements") && name.ends_with(".txt"))
}

pub(super) fn extract(path: &str, name: &str, text: &str, out: &mut FileExtract) {
    match name {
        "cargo.toml" => cargo(path, text, out),
        "cargo.lock" => cargo_lock(text, out),
        "package.json" => npm(path, text, out),
        "package-lock.json" => npm_lock(text, out),
        "go.mod" => go_mod(path, text, out),
        "pom.xml" => pom(path, text, out),
        "build.gradle" | "build.gradle.kts" => gradle(path, text, out),
        "settings.gradle" | "settings.gradle.kts" => {}
        "pyproject.toml" => pyproject(path, text, out),
        "composer.json" => composer(path, text, out),
        "gemfile" => gemfile(path, text, out),
        _ if name.ends_with(".csproj") => csproj(path, text, out),
        _ if name.ends_with(".gemspec") => gemspec(path, text, out),
        _ => requirements(path, text, out),
    }
}

fn exported(path: &str, text: &str, ecosystem: &str, name: &str, version: Option<&str>) -> Item {
    let line = line_containing(text, name);
    Item::new(Kind::Package, package(ecosystem, name), Role::Exports)
        .version(version)
        .attribute("ecosystem", ecosystem)
        .attribute("package", name)
        .confidence(Confidence::High)
        .at(path, line, line)
}

fn linked(path: &str, text: &str, ecosystem: &str, name: &str, version: Option<&str>) -> Item {
    let line = line_containing(text, name);
    Item::new(Kind::Package, package(ecosystem, name), Role::Links)
        .version(
            version
                .map(str::trim)
                .filter(|v| !v.is_empty() && *v != "*"),
        )
        .attribute("ecosystem", ecosystem)
        .attribute("package", name)
        .confidence(Confidence::High)
        .at(path, line, line)
}

fn toml_str<'a>(item: Option<&'a TomlItem>, key: &str) -> Option<&'a str> {
    item?.get(key)?.as_str()
}

fn cargo(path: &str, text: &str, out: &mut FileExtract) {
    let Ok(doc) = text.parse::<DocumentMut>() else {
        return;
    };
    let package_table = doc.get("package");
    if let Some(name) = toml_str(package_table, "name") {
        let version = toml_str(package_table, "version");
        let publish = package_table
            .and_then(|p| p.get("publish"))
            .and_then(|p| p.as_bool());
        if publish != Some(false) {
            out.items.push(exported(path, text, "cargo", name, version));
        }
    }
    let mut tables: Vec<&TomlItem> = ["dependencies", "dev-dependencies", "build-dependencies"]
        .iter()
        .filter_map(|key| doc.get(key))
        .collect();
    if let Some(workspace) = doc.get("workspace")
        && let Some(deps) = workspace.get("dependencies")
    {
        tables.push(deps);
    }
    if let Some(targets) = doc.get("target").and_then(TomlItem::as_table_like) {
        for (_, target) in targets.iter() {
            for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(deps) = target.get(key) {
                    tables.push(deps);
                }
            }
        }
    }
    for table in tables {
        let Some(table) = table.as_table_like() else {
            continue;
        };
        for (key, spec) in table.iter() {
            let (name, version) = if let Some(version) = spec.as_str() {
                (key.to_owned(), Some(version.to_owned()))
            } else if let Some(spec) = spec.as_table_like() {
                // Path and Git dependencies live in this repository or outside any registry.
                if spec.get("path").is_some() {
                    continue;
                }
                let name = spec
                    .get("package")
                    .and_then(TomlItem::as_str)
                    .unwrap_or(key)
                    .to_owned();
                (
                    name,
                    spec.get("version")
                        .and_then(TomlItem::as_str)
                        .map(str::to_owned),
                )
            } else {
                continue;
            };
            out.items
                .push(linked(path, text, "cargo", &name, version.as_deref()));
        }
    }
}

fn cargo_lock(text: &str, out: &mut FileExtract) {
    let Ok(doc) = text.parse::<DocumentMut>() else {
        return;
    };
    let Some(packages) = doc.get("package").and_then(TomlItem::as_array_of_tables) else {
        return;
    };
    for entry in packages.iter() {
        if let (Some(name), Some(version)) = (
            entry.get("name").and_then(TomlItem::as_str),
            entry.get("version").and_then(TomlItem::as_str),
        ) {
            out.locks.insert(package("cargo", name), version.to_owned());
        }
    }
}

const NPM_SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

fn npm(path: &str, text: &str, out: &mut FileExtract) {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    if let Some(name) = json.get("name").and_then(|n| n.as_str()) {
        let version = json.get("version").and_then(|v| v.as_str());
        out.items.push(exported(path, text, "npm", name, version));
    }
    for section in NPM_SECTIONS {
        let Some(deps) = json.get(section).and_then(|d| d.as_object()) else {
            continue;
        };
        for (name, spec) in deps {
            let Some(spec) = spec.as_str() else { continue };
            if ["workspace:", "file:", "link:", "portal:"]
                .iter()
                .any(|prefix| spec.starts_with(prefix))
            {
                continue;
            }
            let version = spec.strip_prefix("npm:").map_or(spec, |aliased| {
                aliased.rsplit_once('@').map_or(aliased, |(_, v)| v)
            });
            out.items
                .push(linked(path, text, "npm", name, Some(version)));
        }
    }
}

fn npm_lock(text: &str, out: &mut FileExtract) {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    let Some(packages) = json.get("packages").and_then(|p| p.as_object()) else {
        return;
    };
    for (key, entry) in packages {
        let Some(name) = key.rsplit("node_modules/").next().filter(|n| !n.is_empty()) else {
            continue;
        };
        if key.matches("node_modules/").count() != 1 {
            continue;
        }
        if let Some(version) = entry.get("version").and_then(|v| v.as_str()) {
            out.locks.insert(package("npm", name), version.to_owned());
        }
    }
}

fn go_mod(path: &str, text: &str, out: &mut FileExtract) {
    let mut in_require = false;
    for (index, raw) in text.lines().enumerate() {
        let line_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let line = raw.split("//").next().unwrap_or("").trim();
        let indirect = raw.contains("// indirect");
        if let Some(module) = line.strip_prefix("module ") {
            let module = module.trim().trim_matches('"');
            out.items.push(
                Item::new(Kind::Package, package("go", module), Role::Exports)
                    .attribute("ecosystem", "go")
                    .attribute("package", module)
                    .confidence(Confidence::High)
                    .at(path, line_number, line_number),
            );
            continue;
        }
        let spec = if line.starts_with("require (") {
            in_require = true;
            continue;
        } else if in_require && line == ")" {
            in_require = false;
            continue;
        } else if in_require {
            line
        } else if let Some(spec) = line.strip_prefix("require ") {
            spec
        } else {
            continue;
        };
        let mut parts = spec.split_whitespace();
        let (Some(module), version) = (parts.next(), parts.next()) else {
            continue;
        };
        if indirect {
            continue;
        }
        out.items.push(
            Item::new(Kind::Package, package("go", module), Role::Links)
                .version(version)
                .attribute("ecosystem", "go")
                .attribute("package", module)
                .confidence(Confidence::High)
                .at(path, line_number, line_number),
        );
    }
}

/// Text of the elements at a given path, collected from a whole XML document.
fn xml_fields(text: &str) -> Vec<(String, String)> {
    let mut reader = quick_xml::Reader::from_str(text);
    let mut stack: Vec<String> = Vec::new();
    let mut fields = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                stack.push(element.local_name().as_ref().to_owned());
            }
            Ok(Event::End(_)) => {
                stack.pop();
            }
            Ok(Event::Text(content)) => {
                let value = content.into_inner().trim().to_owned();
                if !value.is_empty() {
                    fields.push((stack.join("/"), value));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    fields
}

fn pom(path: &str, text: &str, out: &mut FileExtract) {
    let fields = xml_fields(text);
    let get = |key: &str| {
        fields
            .iter()
            .find(|(path, _)| path == key)
            .map(|(_, v)| v.clone())
    };
    let group = get("project/groupId").or_else(|| get("project/parent/groupId"));
    let version = get("project/version").or_else(|| get("project/parent/version"));
    if let (Some(group), Some(artifact)) = (group, get("project/artifactId")) {
        out.items.push(exported(
            path,
            text,
            "maven",
            &format!("{group}:{artifact}"),
            version.as_deref(),
        ));
    }
    // One dependency is a run of fields under project/dependencies/dependency.
    let mut current: (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut flush = |current: &mut (Option<String>, Option<String>, Option<String>)| {
        if let (Some(group), Some(artifact)) = (current.0.take(), current.1.take()) {
            let name = format!("{group}:{artifact}");
            out.items.push(linked(
                path,
                text,
                "maven",
                &name,
                current.2.as_deref().filter(|v| !v.starts_with("${")),
            ));
        }
        *current = (None, None, None);
    };
    for (key, value) in &fields {
        match key.as_str() {
            "project/dependencies/dependency/groupId" => {
                if current.0.is_some() {
                    flush(&mut current);
                }
                current.0 = Some(value.clone());
            }
            "project/dependencies/dependency/artifactId" => current.1 = Some(value.clone()),
            "project/dependencies/dependency/version" => current.2 = Some(value.clone()),
            _ => {}
        }
    }
    flush(&mut current);
}

static GRADLE_DEP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?m)^\s*(?:implementation|api|compileOnly|runtimeOnly|testImplementation|kapt|ksp)\s*\(?\s*["']([\w.\-]+):([\w.\-]+):([^"'$]+)["']"#,
    )
    .expect("valid regex")
});

fn gradle(path: &str, text: &str, out: &mut FileExtract) {
    for captures in GRADLE_DEP.captures_iter(text) {
        let name = format!("{}:{}", &captures[1], &captures[2]);
        out.items
            .push(linked(path, text, "maven", &name, Some(&captures[3])));
    }
}

static PEP508: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*([A-Za-z0-9][A-Za-z0-9._\-]*)\s*(?:\[[^\]]*\])?\s*([^;#]*)").expect("valid")
});

fn pep508(spec: &str) -> Option<(String, Option<String>)> {
    let captures = PEP508.captures(spec)?;
    let version = captures[2]
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();
    Some((
        captures[1].to_owned(),
        (!version.is_empty()).then(|| version.to_owned()),
    ))
}

fn pyproject(path: &str, text: &str, out: &mut FileExtract) {
    let Ok(doc) = text.parse::<DocumentMut>() else {
        return;
    };
    let project = doc.get("project");
    let poetry = doc.get("tool").and_then(|t| t.get("poetry"));
    if let Some(name) = toml_str(project, "name").or_else(|| toml_str(poetry, "name")) {
        let version = toml_str(project, "version").or_else(|| toml_str(poetry, "version"));
        out.items.push(exported(path, text, "pypi", name, version));
    }
    let mut specs = Vec::new();
    if let Some(list) = project
        .and_then(|p| p.get("dependencies"))
        .and_then(|d| d.as_array())
    {
        specs.extend(list.iter().filter_map(|v| v.as_str()).map(str::to_owned));
    }
    if let Some(groups) = project
        .and_then(|p| p.get("optional-dependencies"))
        .and_then(TomlItem::as_table_like)
    {
        for (_, list) in groups.iter() {
            if let Some(list) = list.as_array() {
                specs.extend(list.iter().filter_map(|v| v.as_str()).map(str::to_owned));
            }
        }
    }
    for spec in specs {
        if let Some((name, version)) = pep508(&spec) {
            out.items
                .push(linked(path, text, "pypi", &name, version.as_deref()));
        }
    }
    if let Some(deps) = poetry
        .and_then(|p| p.get("dependencies"))
        .and_then(TomlItem::as_table_like)
    {
        for (name, spec) in deps.iter() {
            if name == "python" {
                continue;
            }
            let version = spec
                .as_str()
                .or_else(|| spec.get("version").and_then(TomlItem::as_str));
            if spec.get("path").is_some() {
                continue;
            }
            out.items.push(linked(path, text, "pypi", name, version));
        }
    }
}

fn requirements(path: &str, text: &str, out: &mut FileExtract) {
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', '-']) || line.contains("://") {
            continue;
        }
        if let Some((name, version)) = pep508(line) {
            let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
            out.items.push(
                Item::new(Kind::Package, package("pypi", &name), Role::Links)
                    .version(version)
                    .attribute("ecosystem", "pypi")
                    .attribute("package", &name)
                    .confidence(Confidence::High)
                    .at(path, number, number),
            );
        }
    }
}

fn csproj(path: &str, text: &str, out: &mut FileExtract) {
    let mut reader = quick_xml::Reader::from_str(text);
    loop {
        match reader.read_event() {
            Ok(Event::Empty(element)) | Ok(Event::Start(element))
                if element.local_name().as_ref() == "PackageReference" =>
            {
                let mut name = None;
                let mut version = None;
                for attribute in element.attributes().flatten() {
                    let value = attribute.value.into_owned();
                    match attribute.key.local_name().as_ref() {
                        "Include" => name = Some(value),
                        "Version" => version = Some(value),
                        _ => {}
                    }
                }
                if let Some(name) = name {
                    out.items
                        .push(linked(path, text, "nuget", &name, version.as_deref()));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    let fields = xml_fields(text);
    let get = |suffix: &str| {
        fields
            .iter()
            .find(|(key, _)| key.ends_with(suffix))
            .map(|(_, v)| v.clone())
    };
    if let Some(id) = get("PropertyGroup/PackageId") {
        let version = get("PropertyGroup/Version");
        out.items
            .push(exported(path, text, "nuget", &id, version.as_deref()));
    }
}

fn composer(path: &str, text: &str, out: &mut FileExtract) {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    if let Some(name) = json.get("name").and_then(|n| n.as_str()) {
        let version = json.get("version").and_then(|v| v.as_str());
        out.items
            .push(exported(path, text, "composer", name, version));
    }
    for section in ["require", "require-dev"] {
        let Some(deps) = json.get(section).and_then(|d| d.as_object()) else {
            continue;
        };
        for (name, spec) in deps {
            if name == "php" || name.starts_with("ext-") || !name.contains('/') {
                continue;
            }
            out.items
                .push(linked(path, text, "composer", name, spec.as_str()));
        }
    }
}

static GEM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^\s*gem\s+['"]([^'"]+)['"](?:\s*,\s*['"]([^'"]+)['"])?"#).expect("valid")
});
static GEMSPEC_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\.name\s*=\s*['"]([^'"]+)['"]"#).expect("valid"));
static GEMSPEC_VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\.version\s*=\s*['"]([^'"]+)['"]"#).expect("valid"));
static GEMSPEC_DEP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"add_(?:runtime_)?dependency\s*\(?\s*['"]([^'"]+)['"](?:\s*,\s*['"]([^'"]+)['"])?"#,
    )
    .expect("valid")
});

fn gemfile(path: &str, text: &str, out: &mut FileExtract) {
    for captures in GEM.captures_iter(text) {
        out.items.push(linked(
            path,
            text,
            "gem",
            &captures[1],
            captures.get(2).map(|m| m.as_str()),
        ));
    }
}

fn gemspec(path: &str, text: &str, out: &mut FileExtract) {
    if let Some(name) = GEMSPEC_NAME.captures(text) {
        let version = GEMSPEC_VERSION.captures(text).map(|c| c[1].to_owned());
        out.items
            .push(exported(path, text, "gem", &name[1], version.as_deref()));
    }
    for captures in GEMSPEC_DEP.captures_iter(text) {
        out.items.push(linked(
            path,
            text,
            "gem",
            &captures[1],
            captures.get(2).map(|m| m.as_str()),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(path: &str, text: &str) -> FileExtract {
        let mut out = FileExtract::default();
        extract(path, &path.to_ascii_lowercase(), text, &mut out);
        out
    }

    fn ids(out: &FileExtract, role: Role) -> Vec<(String, Option<String>)> {
        out.items
            .iter()
            .filter(|i| i.role == role)
            .map(|i| (i.identity.clone(), i.version.clone()))
            .collect()
    }

    #[test]
    fn cargo_manifest_exports_and_links_registry_crates_only() {
        let out = run(
            "Cargo.toml",
            r#"
[package]
name = "orders_client"
version = "1.4.0"

[dependencies]
serde = "1"
pay = { package = "payments-client", version = "^2.1" }
local = { path = "../local" }

[target.'cfg(unix)'.dependencies]
libc = "0.2"
"#,
        );
        assert_eq!(
            ids(&out, Role::Exports),
            [("cargo:orders-client".into(), Some("1.4.0".into()))]
        );
        assert_eq!(
            ids(&out, Role::Links),
            [
                ("cargo:serde".into(), Some("1".into())),
                ("cargo:payments-client".into(), Some("^2.1".into())),
                ("cargo:libc".into(), Some("0.2".into())),
            ]
        );
        assert_eq!(out.items[0].evidence[0].start_line, 3);
    }

    #[test]
    fn npm_and_lock() {
        let out = run(
            "package.json",
            r#"{"name":"@shop/orders","version":"3.0.0","dependencies":{"@shop/pay":"^1.2.0","x":"workspace:*"},"devDependencies":{"vitest":"1"}}"#,
        );
        assert_eq!(
            ids(&out, Role::Exports),
            [("npm:@shop/orders".into(), Some("3.0.0".into()))]
        );
        assert_eq!(ids(&out, Role::Links).len(), 2);
        let lock = run(
            "package-lock.json",
            r#"{"packages":{"":{},"node_modules/@shop/pay":{"version":"1.2.5"},"node_modules/a/node_modules/b":{"version":"1"}}}"#,
        );
        assert_eq!(
            lock.locks.get("npm:@shop/pay").map(String::as_str),
            Some("1.2.5")
        );
        assert_eq!(lock.locks.len(), 1);
    }

    #[test]
    fn go_maven_python_dotnet_composer_ruby() {
        let go = run(
            "go.mod",
            "module example.com/orders\n\nrequire (\n\texample.com/pay v1.2.3\n\tgolang.org/x/net v0.1.0 // indirect\n)\nrequire github.com/a/b v2.0.0\n",
        );
        assert_eq!(
            ids(&go, Role::Links),
            [
                ("go:example.com/pay".into(), Some("v1.2.3".into())),
                ("go:github.com/a/b".into(), Some("v2.0.0".into()))
            ]
        );
        assert_eq!(go.items[0].identity, "go:example.com/orders");

        let pom = run(
            "pom.xml",
            "<project><parent><groupId>com.shop</groupId></parent><artifactId>orders</artifactId><version>2.0</version>\
             <dependencies><dependency><groupId>com.shop</groupId><artifactId>pay-client</artifactId><version>1.1</version></dependency>\
             <dependency><groupId>org.x</groupId><artifactId>y</artifactId></dependency></dependencies></project>",
        );
        assert_eq!(
            ids(&pom, Role::Exports),
            [("maven:com.shop:orders".into(), Some("2.0".into()))]
        );
        assert_eq!(
            ids(&pom, Role::Links),
            [
                ("maven:com.shop:pay-client".into(), Some("1.1".into())),
                ("maven:org.x:y".into(), None)
            ]
        );

        let py = run(
            "pyproject.toml",
            "[project]\nname = \"Orders_API\"\nversion = \"0.3\"\ndependencies = [\"pay-client>=1.2,<2\", \"requests\"]\n",
        );
        assert_eq!(py.items[0].identity, "pypi:orders-api");
        assert_eq!(
            ids(&py, Role::Links),
            [
                ("pypi:pay-client".into(), Some(">=1.2,<2".into())),
                ("pypi:requests".into(), None)
            ]
        );
        let req = run("requirements.txt", "# c\nflask==3.0\n-r other.txt\n");
        assert_eq!(
            ids(&req, Role::Links),
            [("pypi:flask".into(), Some("==3.0".into()))]
        );

        let cs = run(
            "Orders.csproj",
            r#"<Project><PropertyGroup><PackageId>Shop.Orders</PackageId><Version>1.0.0</Version></PropertyGroup><ItemGroup><PackageReference Include="Shop.Pay" Version="2.0.0" /></ItemGroup></Project>"#,
        );
        assert_eq!(
            ids(&cs, Role::Links),
            [("nuget:shop.pay".into(), Some("2.0.0".into()))]
        );
        assert_eq!(
            ids(&cs, Role::Exports),
            [("nuget:shop.orders".into(), Some("1.0.0".into()))]
        );

        let php = run(
            "composer.json",
            r#"{"name":"shop/orders","require":{"php":">=8","shop/pay":"^1.0","ext-json":"*"}}"#,
        );
        assert_eq!(
            ids(&php, Role::Links),
            [("composer:shop/pay".into(), Some("^1.0".into()))]
        );

        let gem = run(
            "Gemfile",
            "source 'x'\ngem 'rails', '~> 7.1'\ngem \"pay\"\n",
        );
        assert_eq!(
            ids(&gem, Role::Links),
            [
                ("gem:rails".into(), Some("~> 7.1".into())),
                ("gem:pay".into(), None)
            ]
        );
        let gradle = run(
            "build.gradle.kts",
            "dependencies {\n  implementation(\"com.shop:pay-client:1.2.0\")\n}\n",
        );
        assert_eq!(
            ids(&gradle, Role::Links),
            [("maven:com.shop:pay-client".into(), Some("1.2.0".into()))]
        );
    }

    #[test]
    fn cargo_lock_records_resolved_versions() {
        let out = run(
            "Cargo.lock",
            "version = 4\n\n[[package]]\nname = \"payments-client\"\nversion = \"2.1.7\"\n",
        );
        assert_eq!(
            out.locks.get("cargo:payments-client").map(String::as_str),
            Some("2.1.7")
        );
    }
}
