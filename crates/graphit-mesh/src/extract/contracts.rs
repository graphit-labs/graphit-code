//! API contracts: OpenAPI and Swagger, AsyncAPI, protobuf and GraphQL.

use super::{FileExtract, line_containing, line_of};
use crate::identity;
use crate::model::{Confidence, Item, Kind, Role};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub(super) fn is_contract(name: &str) -> bool {
    [
        ".proto",
        ".graphql",
        ".gql",
        ".graphqls",
        ".yaml",
        ".yml",
        ".json",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}

pub(super) fn extract(path: &str, name: &str, text: &str, out: &mut FileExtract) {
    if name.ends_with(".proto") {
        proto(text, out);
    } else if name.ends_with(".graphql") || name.ends_with(".gql") || name.ends_with(".graphqls") {
        graphql_schema(path, text, out);
        graphql_operations(path, text, 1, out);
    } else if text.contains("openapi") || text.contains("swagger") || text.contains("asyncapi") {
        let value = if name.ends_with(".json") {
            serde_json::from_str::<Value>(text).ok()
        } else {
            serde_saphyr::from_str::<Value>(text).ok()
        };
        if let Some(value) = value.filter(Value::is_object) {
            if value.get("openapi").is_some() || value.get("swagger").is_some() {
                openapi(path, text, &value, out);
            } else if value.get("asyncapi").is_some() {
                asyncapi(path, text, &value, out);
            }
        }
    }
}

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

fn openapi(path: &str, text: &str, spec: &Value, out: &mut FileExtract) {
    let version = spec
        .pointer("/info/version")
        .and_then(Value::as_str)
        .map(str::to_owned);
    // A server URL or Swagger basePath prefixes every path.
    let prefix = spec
        .pointer("/servers/0/url")
        .and_then(Value::as_str)
        .map(|url| identity::split_url(url).1)
        .or_else(|| {
            spec.get("basePath")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let prefix = prefix.trim_end_matches('/');
    let Some(paths) = spec.get("paths").and_then(Value::as_object) else {
        return;
    };
    for (route, operations) in paths {
        let Some(operations) = operations.as_object() else {
            continue;
        };
        let line = line_containing(text, route);
        for (method, operation) in operations {
            if !METHODS.contains(&method.as_str()) {
                continue;
            }
            let mut item = Item::new(
                Kind::Http,
                identity::http(method, &format!("{prefix}{route}")),
                Role::Serves,
            )
            .version(version.clone())
            .attribute("method", method.to_ascii_uppercase())
            .attribute("path", format!("{prefix}{route}"))
            .attribute("source", "openapi")
            .confidence(Confidence::High)
            .at(path, line, line);
            if let Some(id) = operation.get("operationId").and_then(Value::as_str) {
                item = item.attribute("operation", id);
            }
            out.contract_interfaces.push(item);
        }
    }
}

fn broker_of(protocol: &str) -> &'static str {
    match protocol.to_ascii_lowercase().as_str() {
        p if p.starts_with("kafka") => "kafka",
        p if p.starts_with("amqp") => "rabbitmq",
        "nats" => "nats",
        "sqs" | "sns" => "sqs",
        "googlepubsub" => "pubsub",
        "redis" => "redis",
        "mqtt" | "mqtt5" => "mqtt",
        _ => "topic",
    }
}

fn asyncapi(path: &str, text: &str, spec: &Value, out: &mut FileExtract) {
    let broker = spec
        .get("servers")
        .and_then(Value::as_object)
        .and_then(|servers| servers.values().next())
        .and_then(|server| server.get("protocol"))
        .and_then(Value::as_str)
        .map_or("topic", broker_of);
    let version = spec
        .pointer("/info/version")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let push = |name: &str, sends: bool, out: &mut FileExtract| {
        let line = line_containing(text, name);
        let role = if sends {
            Role::Publishes
        } else {
            Role::Subscribes
        };
        out.items.push(
            Item::new(Kind::Topic, identity::topic(broker, name), role)
                .version(version.clone())
                .attribute("broker", broker)
                .attribute("topic", name)
                .attribute("source", "asyncapi")
                .confidence(Confidence::High)
                .at(path, line, line),
        );
    };
    let Some(channels) = spec.get("channels").and_then(Value::as_object) else {
        return;
    };
    if spec
        .get("asyncapi")
        .and_then(Value::as_str)
        .is_some_and(|v| v.starts_with('2'))
    {
        // AsyncAPI 2 describes what others do: `subscribe` means this application publishes.
        for (name, channel) in channels {
            if channel.get("subscribe").is_some() {
                push(name, true, out);
            }
            if channel.get("publish").is_some() {
                push(name, false, out);
            }
        }
        return;
    }
    let Some(operations) = spec.get("operations").and_then(Value::as_object) else {
        return;
    };
    for operation in operations.values() {
        let sends = match operation.get("action").and_then(Value::as_str) {
            Some("send") => true,
            Some("receive") => false,
            _ => continue,
        };
        let Some(reference) = operation.pointer("/channel/$ref").and_then(Value::as_str) else {
            continue;
        };
        let id = reference.rsplit('/').next().unwrap_or(reference);
        let Some(channel) = channels.get(id) else {
            continue;
        };
        let address = channel.get("address").and_then(Value::as_str).unwrap_or(id);
        push(address, sends, out);
    }
}

static PROTO_PACKAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*package\s+([\w.]+)\s*;").expect("valid"));
static PROTO_SERVICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*service\s+(\w+)\s*\{").expect("valid"));

fn proto(text: &str, out: &mut FileExtract) {
    let Some(package) = PROTO_PACKAGE.captures(text).map(|c| c[1].to_owned()) else {
        return;
    };
    for captures in PROTO_SERVICE.captures_iter(text) {
        out.proto_packages
            .insert(captures[1].to_owned(), package.clone());
    }
}

static GRAPHQL_ROOT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^\s*(?:extend\s+)?type\s+(Query|Mutation|Subscription)\b[^{]*\{")
        .expect("valid")
});
static GRAPHQL_FIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*(\w+)\s*[(:]").expect("valid"));

fn graphql_schema(path: &str, text: &str, out: &mut FileExtract) {
    for root in GRAPHQL_ROOT.captures_iter(text) {
        let whole = root.get(0).expect("match");
        let operation = root[1].to_ascii_lowercase();
        let body_start = whole.end();
        let Some(length) = text[body_start..].find('}') else {
            continue;
        };
        let body = &text[body_start..body_start + length];
        // Nested parentheses spanning lines still start each field on its own line.
        for field in GRAPHQL_FIELD.captures_iter(body) {
            let name = field.get(1).expect("group");
            let line = line_of(text, body_start + name.start());
            out.contract_interfaces.push(
                Item::new(
                    Kind::Graphql,
                    format!("{operation}.{}", name.as_str()),
                    Role::Serves,
                )
                .attribute("operation", operation.clone())
                .attribute("field", name.as_str())
                .attribute("source", "schema")
                .confidence(Confidence::High)
                .at(path, line, line),
            );
        }
    }
}

static GRAPHQL_OPERATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(query|mutation|subscription)\b\s*(?:\w+\s*)?(?:\([^)]*\)\s*)?(?:@\w+\s*)*\{\s*(?:\w+\s*:\s*)?(\w+)")
        .expect("valid")
});

/// Root fields of GraphQL operations in `text`, whose first line is line `line_offset` of the file.
pub(super) fn graphql_operations(path: &str, text: &str, line_offset: u32, out: &mut FileExtract) {
    for captures in GRAPHQL_OPERATION.captures_iter(text) {
        let field = &captures[2];
        if field == "__typename" {
            continue;
        }
        let operation = captures[1].to_ascii_lowercase();
        let line = line_offset + line_of(text, captures.get(0).expect("match").start()) - 1;
        out.items.push(
            Item::new(Kind::Graphql, format!("{operation}.{field}"), Role::Calls)
                .attribute("operation", operation)
                .attribute("field", field)
                .confidence(Confidence::Medium)
                .at(path, line, line),
        );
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

    #[test]
    fn openapi_paths_become_served_routes_with_server_prefix() {
        let out = run(
            "api/openapi.yaml",
            "openapi: 3.0.0\ninfo:\n  version: 2.1.0\nservers:\n  - url: https://orders.example.com/v1\npaths:\n  /orders/{id}:\n    get:\n      operationId: getOrder\n    delete: {}\n",
        );
        let ids: Vec<_> = out
            .contract_interfaces
            .iter()
            .map(|i| i.identity.as_str())
            .collect();
        assert_eq!(ids, ["GET /v1/orders/{}", "DELETE /v1/orders/{}"]);
        assert_eq!(out.contract_interfaces[0].version.as_deref(), Some("2.1.0"));
        assert_eq!(out.contract_interfaces[0].evidence[0].start_line, 7);
        let swagger = run(
            "swagger.json",
            r#"{"swagger":"2.0","basePath":"/api","paths":{"/pay":{"post":{}}}}"#,
        );
        assert_eq!(swagger.contract_interfaces[0].identity, "POST /api/pay");
    }

    #[test]
    fn asyncapi_two_and_three() {
        let v2 = run(
            "asyncapi.yaml",
            "asyncapi: 2.6.0\nservers:\n  prod:\n    protocol: kafka\nchannels:\n  orders.created:\n    subscribe: {}\n  payments.done:\n    publish: {}\n",
        );
        let got: Vec<_> = v2
            .items
            .iter()
            .map(|i| (i.identity.as_str(), i.role))
            .collect();
        assert_eq!(
            got,
            [
                ("kafka:orders.created", Role::Publishes),
                ("kafka:payments.done", Role::Subscribes)
            ]
        );
        let v3 = run(
            "events.yml",
            "asyncapi: 3.0.0\nchannels:\n  c1:\n    address: orders.created\noperations:\n  o1:\n    action: receive\n    channel:\n      $ref: '#/channels/c1'\n",
        );
        assert_eq!(v3.items[0].identity, "topic:orders.created");
        assert_eq!(v3.items[0].role, Role::Subscribes);
    }

    #[test]
    fn proto_and_graphql() {
        let proto_out = run(
            "proto/orders.proto",
            "syntax = \"proto3\";\npackage shop.v1;\nservice OrderService {\n  rpc Get(Req) returns (Res);\n}\n",
        );
        assert_eq!(
            proto_out
                .proto_packages
                .get("OrderService")
                .map(String::as_str),
            Some("shop.v1")
        );
        let schema = run(
            "schema.graphql",
            "type Query {\n  order(id: ID!): Order\n  orders: [Order]\n}\ntype Mutation {\n  pay(id: ID!): Boolean\n}\n",
        );
        let ids: Vec<_> = schema
            .contract_interfaces
            .iter()
            .map(|i| i.identity.as_str())
            .collect();
        assert_eq!(ids, ["query.order", "query.orders", "mutation.pay"]);
        let ops = run(
            "queries.graphql",
            "query GetOrder($id: ID!) {\n  order(id: $id) { id }\n}\n",
        );
        assert_eq!(ops.items[0].identity, "query.order");
        assert_eq!(ops.items[0].role, Role::Calls);
    }

    #[test]
    fn unrelated_yaml_contributes_nothing() {
        assert!(run("k8s/deploy.yaml", "apiVersion: v1\nkind: Service\n").is_empty());
    }
}
