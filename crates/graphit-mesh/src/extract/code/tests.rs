use super::super::{FileExtract, Marker, extract};
use crate::model::{Kind, Role};

fn items(path: &str, text: &str) -> Vec<(Kind, String, Role)> {
    let out: FileExtract = extract(path, text);
    out.items
        .iter()
        .map(|i| (i.kind, i.identity.clone(), i.role))
        .collect()
}

fn has(path: &str, text: &str, kind: Kind, identity: &str, role: Role) {
    let got = items(path, text);
    assert!(
        got.contains(&(kind, identity.to_owned(), role)),
        "{path}: missing {identity} {role:?} in {got:?}"
    );
}

#[test]
fn javascript_routes_clients_and_nest() {
    let js = r#"
const app = express();
app.get('/orders/:id', h);
router.post("/orders", h);
const r = await fetch(`${BASE}/payments/${id}`, { method: 'POST' });
const p = await axios.get('https://payments-svc/v1/payments/42');
this.http.get<Order[]>('/api/orders');
"#;
    has("src/app.ts", js, Kind::Http, "GET /orders/{}", Role::Serves);
    has("src/app.ts", js, Kind::Http, "POST /orders", Role::Serves);
    has(
        "src/app.ts",
        js,
        Kind::Http,
        "POST /payments/{}",
        Role::Calls,
    );
    has(
        "src/app.ts",
        js,
        Kind::Http,
        "GET /v1/payments/{}",
        Role::Calls,
    );
    has("src/app.ts", js, Kind::Http, "GET /api/orders", Role::Calls);
    let out = extract("src/app.ts", js);
    let call = out
        .items
        .iter()
        .find(|i| i.identity == "GET /v1/payments/{}")
        .unwrap();
    assert_eq!(call.host(), Some("payments-svc"));
    assert_eq!(call.evidence[0].start_line, 6);
    assert!(out.markers.contains(&Marker::HttpServer));

    let nest = r#"
@Controller('orders')
export class OrdersController {
  @Get(':id') find() {}
  @Post() create() {}
}"#;
    has(
        "src/orders.controller.ts",
        nest,
        Kind::Http,
        "GET /orders/{}",
        Role::Serves,
    );
    has(
        "src/orders.controller.ts",
        nest,
        Kind::Http,
        "POST /orders",
        Role::Serves,
    );
}

#[test]
fn python_flask_fastapi_django_and_requests() {
    let py = r#"
@app.route("/orders/<int:id>", methods=["GET", "DELETE"])
def order(id): ...
@router.get("/items/{item_id}")
async def item(): ...
r = requests.post(f"{PAY}/payments", json=x)
s = httpx.get("http://stock/stock/1")
"#;
    has("api.py", py, Kind::Http, "GET /orders/{}", Role::Serves);
    has("api.py", py, Kind::Http, "DELETE /orders/{}", Role::Serves);
    has("api.py", py, Kind::Http, "GET /items/{}", Role::Serves);
    has("api.py", py, Kind::Http, "POST /payments", Role::Calls);
    has("api.py", py, Kind::Http, "GET /stock/{}", Role::Calls);
    has(
        "shop/urls.py",
        "urlpatterns = [path('orders/<int:pk>/', v)]",
        Kind::Http,
        "* /orders/{}",
        Role::Serves,
    );
}

#[test]
fn spring_jaxrs_feign_and_rest_template() {
    let java = r#"
@RestController
@RequestMapping("/api/orders")
public class OrderController {
  @GetMapping("/{id}") Order get() {}
  @PostMapping Order create() {}
  @RequestMapping(value = "/x", method = RequestMethod.PUT) void x() {}
  void pay() { restTemplate.postForObject("http://payments/api/payments", req, P.class); }
}"#;
    has(
        "OrderController.java",
        java,
        Kind::Http,
        "GET /api/orders/{}",
        Role::Serves,
    );
    has(
        "OrderController.java",
        java,
        Kind::Http,
        "POST /api/orders",
        Role::Serves,
    );
    has(
        "OrderController.java",
        java,
        Kind::Http,
        "PUT /api/orders/x",
        Role::Serves,
    );
    has(
        "OrderController.java",
        java,
        Kind::Http,
        "POST /api/payments",
        Role::Calls,
    );
    let feign = r#"
@FeignClient(name = "stock-service")
public interface StockClient {
  @GetMapping("/stock/{sku}") Stock get(@PathVariable String sku);
}"#;
    has(
        "StockClient.java",
        feign,
        Kind::Http,
        "GET /stock/{}",
        Role::Calls,
    );
    assert!(
        !items("StockClient.java", feign)
            .iter()
            .any(|(_, _, role)| *role == Role::Serves)
    );
    let out = extract("StockClient.java", feign);
    assert_eq!(out.items[0].host(), Some("stock-service"));
    let jaxrs = r#"
@Path("/users")
public class Users {
  @GET
  @Path("/{id}")
  public User get() {}
}"#;
    has(
        "Users.java",
        jaxrs,
        Kind::Http,
        "GET /users/{}",
        Role::Serves,
    );
}

#[test]
fn go_rust_csharp_ruby_php_routes_and_calls() {
    let go = r#"
mux.HandleFunc("GET /orders/{id}", h)
r.GET("/items/:id", h)
resp, _ := http.Get("http://stock:8080/stock/1")
req, _ := http.NewRequestWithContext(ctx, http.MethodPost, "http://payments/pay", body)
"#;
    has("main.go", go, Kind::Http, "GET /orders/{}", Role::Serves);
    has("main.go", go, Kind::Http, "GET /items/{}", Role::Serves);
    has("main.go", go, Kind::Http, "GET /stock/{}", Role::Calls);
    has("main.go", go, Kind::Http, "POST /pay", Role::Calls);
    assert!(
        !items("main.go", go)
            .iter()
            .any(|(_, id, role)| id == "GET /stock/{}" && *role == Role::Serves)
    );

    let rust = r#"
let app = Router::new()
    .route("/orders/{id}", get(show).delete(remove))
    .route("/health", get(health));
#[get("/items/{id}")]
async fn item() {}
let res = client.post("http://payments/api/pay").send().await?;
"#;
    has(
        "src/main.rs",
        rust,
        Kind::Http,
        "GET /orders/{}",
        Role::Serves,
    );
    has(
        "src/main.rs",
        rust,
        Kind::Http,
        "DELETE /orders/{}",
        Role::Serves,
    );
    has("src/main.rs", rust, Kind::Http, "GET /health", Role::Serves);
    has(
        "src/main.rs",
        rust,
        Kind::Http,
        "GET /items/{}",
        Role::Serves,
    );
    has(
        "src/main.rs",
        rust,
        Kind::Http,
        "POST /api/pay",
        Role::Calls,
    );

    let cs = r#"
[ApiController]
[Route("api/[controller]")]
public class OrdersController : ControllerBase {
  [HttpGet("{id}")] public Order Get() {}
  public async Task Pay() { await _http.PostAsJsonAsync("https://payments/api/pay", x); }
}
app.MapGet("/health", () => "ok");
"#;
    has(
        "OrdersController.cs",
        cs,
        Kind::Http,
        "GET /api/orders/{}",
        Role::Serves,
    );
    has(
        "OrdersController.cs",
        cs,
        Kind::Http,
        "POST /api/pay",
        Role::Calls,
    );
    has(
        "OrdersController.cs",
        cs,
        Kind::Http,
        "GET /health",
        Role::Serves,
    );

    let rails =
        "Rails.application.routes.draw do\n  resources :orders\n  get 'status', to: 's#i'\nend\n";
    has(
        "config/routes.rb",
        rails,
        Kind::Http,
        "GET /orders/{}",
        Role::Serves,
    );
    has(
        "config/routes.rb",
        rails,
        Kind::Http,
        "POST /orders",
        Role::Serves,
    );
    has(
        "config/routes.rb",
        rails,
        Kind::Http,
        "GET /status",
        Role::Serves,
    );
    has(
        "app/client.rb",
        "HTTParty.get('http://stock/stock/1')",
        Kind::Http,
        "GET /stock/{}",
        Role::Calls,
    );

    let php = "Route::get('/orders/{id}', [C::class, 'show']);\n$r = Http::withToken($t)->post('http://payments/pay');\n";
    has(
        "routes/web.php",
        php,
        Kind::Http,
        "GET /orders/{}",
        Role::Serves,
    );
    has("routes/web.php", php, Kind::Http, "POST /pay", Role::Calls);
}

#[test]
fn grpc_servers_and_clients() {
    has(
        "server.go",
        "import pb \"x/pb\"\npb.RegisterOrderServiceServer(s, &srv{})",
        Kind::Grpc,
        "OrderService/*",
        Role::Serves,
    );
    has(
        "client.go",
        "import \"google.golang.org/grpc\"\nc := pb.NewPaymentServiceClient(conn)",
        Kind::Grpc,
        "PaymentService/*",
        Role::Calls,
    );
    has(
        "Svc.java",
        "import io.grpc.*;\nclass S extends OrderServiceGrpc.OrderServiceImplBase {}",
        Kind::Grpc,
        "OrderService/*",
        Role::Serves,
    );
    has(
        "svc.rs",
        "use tonic::*;\nimpl order_service_server::OrderService for Svc {}\nlet c = payment_service_client::PaymentServiceClient::connect(u);",
        Kind::Grpc,
        "PaymentService/*",
        Role::Calls,
    );
    has(
        "svc.rs",
        "use tonic::*;\nimpl order_service_server::OrderService for Svc {}",
        Kind::Grpc,
        "OrderService/*",
        Role::Serves,
    );
    has(
        "Svc.cs",
        "using Grpc.Core;\npublic class S : Greeter.GreeterBase {}",
        Kind::Grpc,
        "Greeter/*",
        Role::Serves,
    );
    has(
        "client.py",
        "import grpc\nstub = orders_pb2_grpc.OrderServiceStub(channel)",
        Kind::Grpc,
        "OrderService/*",
        Role::Calls,
    );
}

#[test]
fn graphql_operations_in_code_and_server_marker() {
    let js = "const Q = gql`\n  query GetOrder($id: ID!) {\n    order(id: $id) { id }\n  }\n`;\nconst server = new ApolloServer({});";
    has("q.ts", js, Kind::Graphql, "query.order", Role::Calls);
    let out = extract("q.ts", js);
    assert_eq!(out.items[0].evidence[0].start_line, 2);
    assert!(out.markers.contains(&Marker::GraphqlServer));
}

#[test]
fn topics_by_broker_and_direction() {
    let java = r#"
import org.springframework.kafka.core.KafkaTemplate;
kafkaTemplate.send("orders.created", e);
@KafkaListener(topics = "payments.done", groupId = "g")
"#;
    has(
        "E.java",
        java,
        Kind::Topic,
        "kafka:orders.created",
        Role::Publishes,
    );
    has(
        "E.java",
        java,
        Kind::Topic,
        "kafka:payments.done",
        Role::Subscribes,
    );
    let js = "const { Kafka } = require('kafkajs');\nawait producer.send({ topic: 'orders.created', messages });\nawait consumer.subscribe({ topic: 'stock.reserved' });";
    has(
        "e.js",
        js,
        Kind::Topic,
        "kafka:orders.created",
        Role::Publishes,
    );
    has(
        "e.js",
        js,
        Kind::Topic,
        "kafka:stock.reserved",
        Role::Subscribes,
    );
    let py = "import pika\nch.basic_publish(exchange='', routing_key='emails', body=b)\nch.basic_consume(queue='orders', on_message_callback=cb)";
    has("w.py", py, Kind::Topic, "rabbitmq:emails", Role::Publishes);
    has("w.py", py, Kind::Topic, "rabbitmq:orders", Role::Subscribes);
    let go = "import \"github.com/nats-io/nats.go\"\nnc.Publish(\"orders.paid\", data)\nnc.QueueSubscribe(\"orders.new\", \"q\", h)";
    has("n.go", go, Kind::Topic, "nats:orders.paid", Role::Publishes);
    has("n.go", go, Kind::Topic, "nats:orders.new", Role::Subscribes);
    // A subscribe on an unrelated object is not a topic.
    assert!(items("x.ts", "obs.subscribe('x')").is_empty());
}

#[test]
fn sql_in_strings_files_orm_and_migrations() {
    let py = r#"
from orders import x
cur.execute("SELECT id FROM orders o JOIN customers c ON c.id = o.customer_id")
cur.execute('UPDATE stock SET qty = 1')
class Order(Base):
    __tablename__ = 'orders'
op.create_table('invoices')
"#;
    has("db.py", py, Kind::Database, "sql:orders", Role::Reads);
    has("db.py", py, Kind::Database, "sql:customers", Role::Reads);
    has("db.py", py, Kind::Database, "sql:stock", Role::Writes);
    has("db.py", py, Kind::Database, "sql:invoices", Role::Owns);
    assert!(
        !items("db.py", py)
            .iter()
            .any(|(_, id, _)| id == "sql:x" || id == "sql:import")
    );
    has(
        "migrations/001.sql",
        "CREATE TABLE IF NOT EXISTS public.orders (id int);\nINSERT INTO audit VALUES (1);",
        Kind::Database,
        "sql:orders",
        Role::Owns,
    );
    has(
        "migrations/001.sql",
        "INSERT INTO audit VALUES (1);",
        Kind::Database,
        "sql:audit",
        Role::Writes,
    );
    // Prose in a string is not SQL.
    assert!(items("t.py", "msg = 'select the item from the list'").is_empty());
    assert!(
        items("t.py", "msg = 'remove it from the list'").is_empty(),
        "plain prose with from"
    );
}
