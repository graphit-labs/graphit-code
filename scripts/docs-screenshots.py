#!/usr/bin/env python3
"""Documentation screenshots of the web UIs, taken from the invented Aster Delivery project.

    scripts/docs-screenshots.py demo <dir>           # write the demo project and commit it
    scripts/docs-screenshots.py seed <dir>           # add its session, tasks, notes and memories
    scripts/docs-screenshots.py capture --code URL [--broker URL] [--out docs/site/assets]

Run `seed` and the daemon with a scratch HOME so your own Graphit data stays untouched:
`graphit init --agent claude` in the demo folder, then `graphit daemon foreground` there.
For the Broker shot, sign in to a Broker with Aster-themed projects and grants and set
BROKER_USER, BROKER_PASSWORD and BROKER_TOTP_SECRET. Needs Python Playwright with Chromium.
"""
import argparse
import base64
import hashlib
import hmac
import json
import pathlib
import struct
import subprocess
import time

DEMO = {
    "go.mod": "module example.com/aster-delivery\n\ngo 1.23\n",
    "README.md": "# Aster Delivery\n\nAn invented grocery-delivery backend used for Graphit's documentation screenshots.\n",
    "api/checkout.go": '''// Package api exposes the HTTP entry points for ordering.
package api

import (
	"context"
	"errors"
	"time"

	"example.com/aster-delivery/orders"
	"example.com/aster-delivery/payments"
)

// CheckoutRequest is what the storefront sends when a customer pays.
type CheckoutRequest struct {
	CartID     string
	CustomerID string
	Payment    payments.Method
}

// Checkout reserves stock, charges the customer and places the order.
func Checkout(ctx context.Context, svc *orders.Service, req CheckoutRequest) (orders.Order, error) {
	if req.CartID == "" {
		return orders.Order{}, errors.New("checkout: empty cart")
	}
	return svc.PlaceOrder(ctx, orders.Draft{CartID: req.CartID, CustomerID: req.CustomerID, Payment: req.Payment})
}

// RetryCheckout retries a checkout that failed on a payment timeout.
// The order draft is idempotent on CartID, so a retry never charges twice.
func RetryCheckout(ctx context.Context, svc *orders.Service, req CheckoutRequest, attempts int) (orders.Order, error) {
	var last error
	for i := 0; i < attempts; i++ {
		order, err := Checkout(ctx, svc, req)
		if !errors.Is(err, payments.ErrTimeout) {
			return order, err
		}
		last = err
		time.Sleep(time.Duration(i+1) * 200 * time.Millisecond)
	}
	return orders.Order{}, last
}
''',
    "orders/service.go": '''// Package orders owns the order lifecycle from draft to fulfilment.
package orders

import (
	"context"

	"example.com/aster-delivery/events"
	"example.com/aster-delivery/inventory"
	"example.com/aster-delivery/payments"
)

// Draft is an order before stock is reserved and payment is taken.
type Draft struct {
	CartID     string
	CustomerID string
	Payment    payments.Method
}

// Order is a placed order.
type Order struct {
	ID     string
	CartID string
	Status string
}

// Service places orders.
type Service struct {
	Stock    *inventory.Store
	Payments payments.Gateway
	Events   events.Publisher
}

// PlaceOrder reserves stock, charges the customer and publishes OrderPlaced.
// Stock is released again when the charge fails.
func (s *Service) PlaceOrder(ctx context.Context, d Draft) (Order, error) {
	reservation, err := s.Stock.Reserve(ctx, d.CartID)
	if err != nil {
		return Order{}, err
	}
	if err := s.Payments.Charge(ctx, d.CustomerID, d.Payment, reservation.Total); err != nil {
		s.Stock.Release(ctx, reservation)
		return Order{}, err
	}
	order := Order{ID: "ord_" + d.CartID, CartID: d.CartID, Status: "placed"}
	s.Events.Publish(ctx, events.OrderPlaced{OrderID: order.ID})
	return order, nil
}

// Cancel releases stock and refunds a placed order.
func (s *Service) Cancel(ctx context.Context, order Order) error {
	if err := s.Payments.Refund(ctx, order.ID); err != nil {
		return err
	}
	s.Events.Publish(ctx, events.OrderCancelled{OrderID: order.ID})
	return nil
}
''',
    "inventory/store.go": '''// Package inventory tracks stock per warehouse.
package inventory

import "context"

// Reservation holds stock for one cart until payment succeeds.
type Reservation struct {
	CartID string
	Total  int64
}

// Store is the stock ledger.
type Store struct{ held map[string]Reservation }

// Reserve holds the cart's items and returns the amount to charge.
func (s *Store) Reserve(ctx context.Context, cartID string) (Reservation, error) {
	r := Reservation{CartID: cartID, Total: 4990}
	if s.held == nil {
		s.held = map[string]Reservation{}
	}
	s.held[cartID] = r
	return r, nil
}

// Release returns reserved items to stock.
func (s *Store) Release(ctx context.Context, r Reservation) { delete(s.held, r.CartID) }
''',
    "payments/gateway.go": '''// Package payments talks to the card processor.
package payments

import (
	"context"
	"errors"
)

// ErrTimeout means the processor did not answer in time; the charge may be retried.
var ErrTimeout = errors.New("payments: processor timeout")

// Method is a tokenised payment method.
type Method struct{ Token string }

// Gateway charges and refunds customers.
type Gateway interface {
	Charge(ctx context.Context, customerID string, m Method, amount int64) error
	Refund(ctx context.Context, orderID string) error
}
''',
    "events/publish.go": '''// Package events publishes domain events to the message bus.
package events

import "context"

// OrderPlaced is published once an order is paid.
type OrderPlaced struct{ OrderID string }

// OrderCancelled is published when an order is refunded.
type OrderCancelled struct{ OrderID string }

// Publisher sends events.
type Publisher interface {
	Publish(ctx context.Context, event any)
}
''',
    "docs/order-fulfillment.md": '''# Order fulfillment contract

Checkout turns a cart into a paid order in one call. The storefront calls `api.Checkout`, or
`api.RetryCheckout` when it is safe to retry.

## Steps

1. `inventory.Reserve` holds the cart's items and returns the amount to charge.
2. `payments.Charge` takes the payment. On failure, `inventory.Release` returns the items first.
3. `OrderPlaced` is published only after the charge succeeds.

## Errors

| Error | What the storefront sees | Retried |
|---|---|---|
| `payments.ErrTimeout` | "Still processing", then the result | up to 3 times, 200 ms, 400 ms, 600 ms |
| card declined | the decline reason at once | no |
| empty cart | "Your cart is empty" | no |

## Why retries are safe

Order drafts are idempotent on `CartID`: a repeated `PlaceOrder` returns the stored order, so
`RetryCheckout` never charges a customer twice, even when the processor times out after charging.

```go
order, err := api.RetryCheckout(ctx, svc, req, 3)
```

See also the [payment timeouts runbook](payment-timeouts.md).
''',
    "docs/payment-timeouts.md": '''# Payment timeouts runbook

When the card processor is slow, checkouts return `payments.ErrTimeout`.

- **Check first:** the processor status page and the `checkout_retry_total` metric.
- **Expected:** most timeouts succeed on the first retry. Customers are never charged twice,
  because drafts are idempotent on `CartID` (see the [order fulfillment contract](order-fulfillment.md)).
- **Escalate** when more than 5% of checkouts need a third attempt for ten minutes.
''',
}


def demo(directory: pathlib.Path) -> None:
    for name, text in DEMO.items():
        path = directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    git = ["git", "-C", str(directory), "-c", "user.name=Aster Demo", "-c", "user.email=demo@aster.invalid"]
    subprocess.run(["git", "init", "-q", str(directory)], check=True)
    subprocess.run([*git, "add", "-A"], check=True)
    subprocess.run([*git, "commit", "-qm", "Aster Delivery demo"], check=True)


def graphit(directory: pathlib.Path, *args: str) -> dict:
    out = subprocess.run(["graphit", "--json", "--non-interactive", *args], cwd=directory, check=True,
                         capture_output=True, text=True).stdout
    return json.loads(out) if out.strip() else {}


def record_id(reply) -> str:
    if isinstance(reply, dict):
        for key in ("id", "record_id", "task_id", "session_id"):
            if isinstance(reply.get(key), str):
                return reply[key]
        reply = list(reply.values())
    for value in reply if isinstance(reply, list) else []:
        found = record_id(value)
        if found:
            return found
    return ""


def seed(directory: pathlib.Path) -> None:
    def save(*args: str) -> str:
        return record_id(graphit(directory, "task", "save", *args))

    def status(record: str, value: str) -> None:
        graphit(directory, "task", "save", "--id", record, "--status", value)

    def note(record: str, body: str, kind: str, *extra: str) -> None:
        graphit(directory, "task", "note", record, body, "--kind", kind, *extra)

    ses = save("--kind", "session", "--title", "Retry checkout on payment timeouts",
               "--description", "Storefront checkouts fail when the card processor times out. Retry those "
               "timeouts safely, without charging a customer twice.",
               "--strategy", "Make order drafts idempotent first, then add bounded retries in the API layer.")
    t1 = save("--kind", "task", "--session-id", ses, "--title", "Make order drafts idempotent on CartID",
              "--priority", "1", "--description", "Placing the same draft twice must return the same order.",
              "--acceptance", "A second PlaceOrder with the same CartID returns the first order",
              "--acceptance", "Stock is reserved once per cart")
    t2 = save("--kind", "task", "--session-id", ses, "--title", "Release stock when a charge fails",
              "--priority", "2", "--description", "A failed charge must not leave items reserved.",
              "--acceptance", "Stock.Release runs on every failed charge")
    t3 = save("--kind", "task", "--session-id", ses, "--title", "Add bounded retries to RetryCheckout",
              "--priority", "1", "--description", "RetryCheckout retries payments.ErrTimeout up to three times "
              "with a growing delay. Any other error returns to the storefront at once.",
              "--acceptance", "Timeouts retry at most three times",
              "--acceptance", "No customer is charged twice",
              "--acceptance", "Other payment errors return immediately", "--depends-on", t1)
    save("--kind", "task", "--session-id", ses, "--title", "Publish OrderCancelled on refunds", "--priority", "3",
         "--description", "Downstream services need an event when a paid order is refunded.",
         "--acceptance", "Cancel publishes OrderCancelled after a successful refund")

    status(ses, "in_progress")
    status(t1, "in_progress")
    note(t1, "Drafts are keyed by CartID; a repeated PlaceOrder returns the stored order.", "decision")
    status(t1, "completed")
    status(t2, "in_progress")
    status(t2, "completed")
    status(t3, "in_progress")
    note(t3, "RetryCheckout retries only payments.ErrTimeout; card declines return at once.", "progress",
         "--next-step", "Add a test that a timeout after a successful charge does not charge twice.")
    note(t3, "The processor can time out after it has charged the card. Idempotent drafts make the retry safe.",
         "problem")
    note(ses, "Drafts are idempotent and failed charges release stock. RetryCheckout is in review.", "progress",
         "--next-step", "Cover a timeout that happens after the card was charged.")

    for title, kind, tags, body, *mandatory in [
        ("Checkout retries only payment timeouts", "decision", ["checkout", "payments"],
         "RetryCheckout retries `payments.ErrTimeout` up to three times with a growing delay. Declines and "
         "validation errors go straight back to the storefront, so customers see them at once.", "--mandatory"),
        ("Order drafts are idempotent on CartID", "convention", ["orders"],
         "`PlaceOrder` must return the existing order for a repeated CartID. Every retry path relies on this "
         "to avoid double charges."),
        ("Release stock before returning a charge error", "fact", ["inventory"],
         "When `Payments.Charge` fails, `Stock.Release` runs before the error is returned, so a failed "
         "checkout never holds items."),
    ]:
        tag_args = [arg for tag in tags for arg in ("--tag", tag)]
        graphit(directory, "memory", "save", "--title", title, "--classification", kind, "--body", body,
                *tag_args, *mandatory)


def totp(secret: str, now: float | None = None) -> str:
    key = base64.b32decode(secret.upper() + "=" * (-len(secret) % 8))
    digest = hmac.new(key, struct.pack(">Q", int((now or time.time()) // 30)), hashlib.sha1).digest()
    offset = digest[-1] & 0x0F
    return f"{(struct.unpack('>I', digest[offset:offset + 4])[0] & 0x7FFFFFFF) % 1_000_000:06d}"


def capture(code: str, broker: str | None, out: pathlib.Path) -> None:
    import os
    from playwright.sync_api import sync_playwright

    def shot(page, name: str) -> None:
        page.wait_for_load_state("networkidle")
        page.evaluate("document.fonts.ready")
        page.wait_for_timeout(500)
        page.screenshot(path=str(out / name), type="jpeg", quality=88)
        print("wrote", out / name)

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch()
        context = browser.new_context(viewport={"width": 1600, "height": 1100}, color_scheme="light",
                                      locale="en-US", reduced_motion="reduce")
        # Text search, so the shot does not depend on an embedding model being installed.
        context.add_init_script("localStorage.setItem('graphit.code.search', JSON.stringify({mode: 'fts'}))")
        page = context.new_page()

        page.goto(f"{code}/code?q=Checkout")
        page.get_by_text("Checkout", exact=True).first.click()
        page.get_by_role("heading", name="Checkout").wait_for()
        shot(page, "code-investigation.jpg")

        page.goto(f"{code}/docs")
        page.get_by_text("Order fulfillment contract", exact=True).first.click()
        page.get_by_role("heading", name="Order fulfillment contract").wait_for()
        shot(page, "code-knowledge.jpg")

        page.goto(f"{code}/work")
        page.get_by_text("Retry checkout on payment timeouts", exact=True).first.click()
        page.get_by_text("Add bounded retries to RetryCheckout", exact=True).first.click()
        page.get_by_text("Done when", exact=False).first.wait_for()
        shot(page, "code-evidence.jpg")

        if broker:
            page.goto(f"{broker}/admin/")
            page.get_by_label("Username").fill(os.environ["BROKER_USER"])
            page.get_by_label("Password").fill(os.environ["BROKER_PASSWORD"])
            page.keyboard.press("Enter")
            page.get_by_label("6-digit code").fill(totp(os.environ["BROKER_TOTP_SECRET"]))
            page.keyboard.press("Enter")
            page.wait_for_url("**/admin/projects")
            page.goto(f"{broker}/admin/access")
            page.get_by_role("heading", name="Access").wait_for()
            page.get_by_role("combobox", name="Person or team").click()
            page.get_by_role("option", name="Team checkout").click()
            page.get_by_role("combobox", name="Project").click()
            page.get_by_role("option", name="aster-delivery").click()
            shot(page, "broker-access.jpg")
        browser.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("demo", "seed"):
        commands.add_parser(name).add_argument("dir", type=pathlib.Path)
    cap = commands.add_parser("capture")
    cap.add_argument("--code", required=True, help="Graphit UI base URL, for example http://127.0.0.1:8100")
    cap.add_argument("--broker", help="Broker base URL")
    cap.add_argument("--out", type=pathlib.Path, default=pathlib.Path("docs/site/assets"))
    args = parser.parse_args()
    if args.command == "demo":
        demo(args.dir)
    elif args.command == "seed":
        seed(args.dir)
    else:
        capture(args.code.rstrip("/"), args.broker and args.broker.rstrip("/"), args.out)


if __name__ == "__main__":
    main()
