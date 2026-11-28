import { useCallback, useState, useRef, useEffect } from "react";
import { nativeAstApi, astSelection, type AstImportedSource } from '@/api/nativeAst';
import { nativeSelectionKey } from '@/api/nativeRecordNavigation';
import type { TaskContext } from '@/api/task';
import { invalidateTaskWorkspace } from '@/components/task/taskWorkspaceState';
import { WorkNotice } from "@/components/shared/EngineeringUI";

interface QueryBarProps {
  contextId?: string;
  selection?: TaskContext | null;
  nativeProject?: boolean;
  importedSource?: AstImportedSource | null;
  onQueryResult: (result: unknown, executedQuery: string) => void;
  onQueryAbort?: (controller: AbortController) => void;
  onQueryStart?: (query: string) => () => boolean;
  onQueryError?: (error: string) => void;
  loading: boolean;
  setLoading: (value: boolean) => void;
  collapsed?: boolean;
  onCollapsedClick?: () => void;
}
const EXAMPLES = [
  "MATCH (n) RETURN n LIMIT 50",
  "MATCH (n:Function) RETURN n LIMIT 30",
  "MATCH (caller:Function)-[:CALLS]->(callee:Function) WHERE caller.name = 'handleRequest' RETURN DISTINCT callee.uid AS uid, callee.name AS name, callee.path AS path LIMIT 40",
  "MATCH (n:File) RETURN n LIMIT 20",
];
export function QueryBar({
  contextId,
  selection,
  nativeProject,
  importedSource,
  onQueryResult,
  onQueryStart,
  onQueryAbort,
  onQueryError,
  loading,
  setLoading,
}: QueryBarProps) {
  const isNativeProject = nativeProject ?? (!contextId || contextId === "project");
  const [query, setQuery] = useState("");
  const [error, setError] = useState("");
  const generation = useRef(0);
  const abort = useRef<AbortController | null>(null);
  const scope = JSON.stringify([nativeSelectionKey(selection ?? null), contextId, isNativeProject, importedSource]);
  const [executionScope, setExecutionScope] = useState(scope);
  if (executionScope !== scope) {
    setExecutionScope(scope);
    setError("");
  }
  const abortScope = useCallback(() => { generation.current++; abort.current?.abort(); }, []);
  useEffect(() => {
    let active = true;
    // The loading indicator belongs to the parent, outside this component's state.
    queueMicrotask(() => { if (active) setLoading(false); });
    return () => { active = false; abortScope(); };
  }, [scope, setLoading, abortScope]);
  const execute = async () => {
    if (!query.trim()) return;
    abort.current?.abort(); const controller = new AbortController(); abort.current = controller;
    const id = ++generation.current;
    const isCurrent = onQueryStart?.(query.trim()) ?? (() => true);
    onQueryAbort?.(controller);
    setLoading(true);
    setError("");
    try {
      if (isNativeProject && !selection) throw new Error('Select an AST working context before querying.');
      if (!isNativeProject && !importedSource) throw new Error('Select an installed AST context before querying.');
      const result = isNativeProject
        ? await nativeAstApi.query(astSelection(selection!), query.trim(), {}, controller.signal)
        : await nativeAstApi.importedQuery(importedSource!, query.trim(), {}, controller.signal);
      if (id === generation.current && !controller.signal.aborted && isCurrent()) onQueryResult(result, query.trim());
    } catch (e) {
      if (id === generation.current && !controller.signal.aborted && isCurrent()) { if (isNativeProject) invalidateTaskWorkspace(e, 'ast'); if (onQueryError) onQueryError((e as Error).message); else setError((e as Error).message); }
    } finally {
      if (id === generation.current && isCurrent()) setLoading(false);
    }
  };
  return (
    <div className="work-form">
      {error && (
        <WorkNotice tone="error" title="Query could not complete">
          {error}
        </WorkNotice>
      )}
      <label className="work-field">
        <span>Cypher query</span>
        <textarea
          rows={5}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="MATCH (n:Function) RETURN n LIMIT 30"
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              if (!loading) void execute();
            }
          }}
        />
      </label>
      <div className="work-actions">
        <button
          className="work-button primary"
          onClick={() => void execute()}
          disabled={loading || !query.trim()}
        >
          {loading ? "Running…" : "Run query"}
        </button>
        <small className="text-muted-foreground">
          ⌘ / Ctrl + Enter · read-only execution
        </small>
        {loading && <button className="work-button" onClick={() => { abort.current?.abort(); generation.current++; setLoading(false); setError("Query stopped."); }}>Cancel query</button>}
      </div>
      <details className="work-disclosure">
        <summary>Query starters</summary>
        <div className="work-form">
          {EXAMPLES.map((q) => (
            <button
              className="text-left text-xs font-mono text-primary"
              key={q}
              onClick={() => setQuery(q)}
            >
              {q}
            </button>
          ))}
        </div>
      </details>
    </div>
  );
}
export function QueryBarCollapsed({ onClick }: { onClick: () => void }) {
  return (
    <button className="work-button" onClick={onClick}>
      Open query editor
    </button>
  );
}
export function QueryBarCollapseButton({ onClick }: { onClick: () => void }) {
  return (
    <button className="work-button" onClick={onClick}>
      Close query editor
    </button>
  );
}
