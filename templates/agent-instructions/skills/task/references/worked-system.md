# Worked example: several deliveries

Request: "Replace the nightly CSV export with a streaming export API, and migrate the two internal consumers."

One session holds the demand; the plan groups the work under parent tasks and orders it with dependencies:

| Task | parent_id | depends_on | Acceptance |
| --- | --- | --- | --- |
| A. Streaming export API | none | none | Endpoint streams all rows; load test passes |
| A1. Paged reader in the store | A | none | Reader tests cover empty and large tables |
| A2. HTTP endpoint | A | A1 | Endpoint tests pass; API guide updated |
| B. Migrate the billing consumer | none | A2 | Billing reads the API; its CSV job is removed |
| C. Migrate the reporting consumer | none | A2 | Reporting reads the API; its CSV job is removed |
| D. Remove the CSV export | none | B, C | No code or docs mention the CSV export |

B and C become ready together once A2 is completed, so they can run in parallel. When a consumer turns out to need a filter the API lacks, add a task under A, make the consumer depend on it, and note the decision on the session (`{{ mcp_tool_task_note }}` with `kind: "decision"`).

Close each parent task when its subtasks are completed, and the session after D.
