# Worked cases

## Changing a route

The order service will drop the `status` field from `GET /orders/{}`.

1. `{"operation": "impact", "kind": "http", "identity": "GET /orders/{}"}` lists `web` and `billing` (depth 1) and `reports` through `billing` (depth 2).
2. Each consumer edge carries evidence such as `web: src/api/orders.ts:31`; read it with AST (`project: "web"`) to see whether `status` is used.
3. Report the systems that read `status`, their versions and anchors, and plan the change in Task. An `ambiguous` or `unresolved` edge is an open question, not a safe consumer.

## Taking a database down

The team plans to migrate `orders-db` to a new server.

1. Find the node in `graph` or in `system` (`resource:postgres://orders-db`).
2. `{"operation": "outage", "system": "resource:postgres://orders-db"}` returns `orders` down at depth 1, `web` down at depth 2 through an HTTP call, and `notifications` degraded through the `kafka:orders.created` topic.
3. Report down and degraded systems separately with their paths. A `resource:...@<project>` node is local to that project: other systems naming `postgres://local` do not share it.

## Recording a hidden call

A new refund client builds its URL from configuration, so the extractor cannot see it.

1. Save: `{"side": "consumes", "kind": "http", "identity": "POST /refunds", "target": "payments", "evidence": [{"path": "src/refund.rs", "line": 42}], "note": "base URL from PAYMENTS_URL"}`.
2. `{"operation": "providers", "kind": "http"}` now shows the edge to `payments`; `resolved` confirms that `payments` provides the route, `drift` means it does not.
3. If the extractor reports a call that does not exist (a test fixture URL), save `{"side": "ignore", "kind": "http", "identity": "GET /fixtures*"}` instead of leaving a false edge.
