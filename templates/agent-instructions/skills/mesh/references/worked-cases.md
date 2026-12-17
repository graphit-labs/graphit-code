# Worked cases

## Adding a client while implementing a feature

The task adds refunds to `orders`, calling `payments`.

1. While writing the client, `{"operation": "lookup", "query": "payments"}` returns the project `payments` (exact). The configuration names the host `payments-svc.internal`; `lookup` with it returns `payments` too (an alias), so it is the same system.
2. In the same change: `{"side": "consumes", "kind": "http", "identity": "POST /refunds", "target": "payments", "evidence": [{"path": "src/refund.rs", "line": 42}], "note": "base URL from PAYMENTS_URL"}`.
3. `{"operation": "providers", "kind": "http"}` shows the edge. `drift` means `payments` does not list `POST /refunds`: if `payments` really serves it, its mesh is out of date; record it there when you work in `payments`, or report it.

## Changing a route

The order service will drop the `status` field from `GET /orders/{}` and rename it to `GET /v2/orders/{}`.

1. `{"operation": "impact", "kind": "http", "identity": "GET /orders/{}"}` lists `web` and `billing` (depth 1) and `reports` through `billing` (depth 2).
2. Each consumer edge carries evidence such as `web: src/api/orders.ts:31`; read it with AST (`project: "web"`) to see whether `status` is used.
3. With the code change: save `provides` `GET /v2/orders/{}` and delete `provides` `GET /orders/{}`. The consumers' edges turn to `drift` until their own mesh follows: report them with their anchors, or update them when you change those systems too.

## Mapping a system with an empty mesh

The session says `.{{ brand }}/mesh.yaml` records nothing for `notifications`.

1. AST finds an Express router (`src/routes.ts`): save each route under `provides`.
2. A Kafka consumer subscribes to `orders.created`: `lookup` `orders` returns the project; save `{"side": "consumes", "kind": "topic", "identity": "kafka:orders.created", "target": "orders", "evidence": [...]}`.
3. `config/default.yml` holds `smtp.sendgrid.net` and `redis://notifications-cache:6379`. `lookup` `sendgrid` finds nothing: register `{"side": "external", "identity": "sendgrid", "name": "SendGrid", "aliases": ["smtp.sendgrid.net"]}` and save the dependency with `target: "external:sendgrid"`. The cache is a resource: `{"side": "consumes", "kind": "resource", "identity": "redis://notifications-cache", "evidence": [...]}`.
4. `{"side": "description", "identity": "Sends order and billing notifications by e-mail"}`, then `drift` for what still points nowhere.

## Avoiding a duplicate

`billing` calls `https://api.stripe.com/v1/invoices`.

1. `lookup` `api.stripe.com` returns `external:stripe` (registered by `orders`, exact by alias): save the dependency with `target: "external:stripe"`; the registration is copied into this file.
2. Had you tried to register `{"side": "external", "identity": "stripe-api", "name": "Stripe API"}`, the save would be refused as `external_conflicts`, naming `Stripe (external:stripe, external)`: use that system instead.
3. A refused save that names a system you checked is different (`payment-gateway` is not `payments`) is repeated with `"confirm_distinct": ["<that id>"]`.

## A system not installed here

`orders` consumes `inventory`, which is not on this machine.

1. Hub search finds the project `inventory` with its id.
2. Save with `"target": "<inventory's id>", "target_name": "inventory"`. The edge is `unresolved` here (its mesh is not here) and resolves on the Broker, which holds every system's mesh.

## Taking a database down

The team plans to migrate `orders-db` to a new server.

1. `lookup` `orders-db` (or `graph`) gives the node `resource:postgres://orders-db`.
2. `{"operation": "outage", "system": "resource:postgres://orders-db"}` returns `orders` down at depth 1, `web` down at depth 2 through an HTTP call, and `notifications` degraded through the `kafka:orders.created` topic.
3. Report down and degraded systems separately with their paths. When the migration lands, save the new identity and delete the old one in every system that uses it.

## Finding what an entry used to be

A person asks why the invoices job stopped calling `payments`, and the mesh shows no such call.

1. `graphit_mesh` `search` with `query: "invoices payments"`: one hit in `invoices`, `POST /refunds` to `payments`, not current, removed in revision 7 on 2026-11-18.
2. `graphit_mesh` `compare` with `system: "invoices"`, `revision: 6`, `to_revision: 7`: the same change removed that call and added `kafka:payments.refunded`.
3. Answer with the dates: until 18 November it called the route; since then it consumes the topic. The evidence in revision 6 (`graphit_mesh` `system` with `revision: 6`) is where the call was, which may no longer be in the file.
