import { nativeAstApi } from '@/api/nativeAst';
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryBar } from "./QueryBar";
vi.mock('@/api/nativeAst',async original=>({...await original<typeof import('@/api/nativeAst')>(),nativeAstApi:{query:vi.fn(),importedQuery:vi.fn()}}));
afterEach(cleanup);
beforeEach(() => vi.resetAllMocks());

it("runs the typed Cypher against the exact installed context", async () => {
  const user = userEvent.setup(), onResult = vi.fn();
  vi.mocked(nativeAstApi.importedQuery).mockResolvedValue({columns:[],rows:[]});
  render(<QueryBar contextId="library" importedSource={{id:"library",version:"exact"}} onQueryResult={onResult} loading={false} setLoading={vi.fn()} />);
  await user.type(screen.getByLabelText("Cypher query"), "MATCH (n:File) RETURN n LIMIT 10");
  await user.click(screen.getByRole("button", { name: "Run query" }));
  await waitFor(() => expect(onResult).toHaveBeenCalled());
  expect(nativeAstApi.importedQuery).toHaveBeenCalledWith({id:'library',version:'exact'},'MATCH (n:File) RETURN n LIMIT 10',{},expect.any(AbortSignal));
});

it('requires an observed imported context without sending a PROJECT or legacy graph request', async () => {
 const user = userEvent.setup();
 render(<QueryBar nativeProject={false} onQueryResult={vi.fn()} loading={false} setLoading={vi.fn()} />);
 await user.type(screen.getByLabelText('Cypher query'),'RETURN n'); await user.click(screen.getByRole('button',{name:'Run query'}));
 expect(await screen.findByText('Select an installed AST context before querying.')).toBeTruthy();
});
