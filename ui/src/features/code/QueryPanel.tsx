import { useId, useState, type KeyboardEvent } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { ChevronDown, Play, Table2 } from 'lucide-react'
import { useCypher } from '@/api/queries'
import type { QueryCell } from '@/api/schemas'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Kbd, modKey } from '@/components/ui/kbd'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/input'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { symbolPath } from './paths'
import { SymbolIcon } from './SymbolIcon'

const EXAMPLES = [
  { id: 'mostCalled', query: 'MATCH (caller:Function)-[:CALLS]->(f:Function)\nRETURN f, count(caller) AS callers\nORDER BY callers DESC\nLIMIT 25' },
  { id: 'inFile', query: "MATCH (f:Function)\nWHERE f.path ENDS WITH 'local_ui.rs'\nRETURN f\nLIMIT 50" },
  { id: 'uncalled', query: 'MATCH (f:Function)\nWHERE NOT ()-[:CALLS]->(f)\nRETURN f\nLIMIT 50' },
] as const

/** Graph query (Cypher) for people who know the schema. Read-only. */
export function QueryPanel() {
  const { t } = useTranslation()
  const uid = useId()
  const run = useCypher()
  const [text, setText] = useState<string>(EXAMPLES[0].query)

  const submit = () => text.trim() && run.mutate(text)
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
      event.preventDefault()
      submit()
    }
  }

  return (
    <div className="grid gap-4">
      <div className="grid gap-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Label htmlFor={`${uid}-q`}>{t('code.query.label')}</Label>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="sm">
                {t('code.query.examples')}
                <ChevronDown />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent>
              {EXAMPLES.map((example) => (
                <DropdownMenuItem key={example.id} onSelect={() => setText(example.query)}>
                  {t(`code.query.example.${example.id}`)}
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
        <Textarea
          id={`${uid}-q`}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={onKeyDown}
          spellCheck={false}
          rows={6}
          className="bg-code-bg font-mono text-sm leading-5"
          aria-invalid={run.isError || undefined}
          aria-describedby={`${uid}-help`}
        />
        <div className="flex flex-wrap items-center gap-3">
          <p id={`${uid}-help`} className="min-w-0 flex-1 text-sm text-fg-muted">
            {t('code.query.help')} <Kbd>{modKey}</Kbd>+<Kbd>↵</Kbd>
          </p>
          <Button variant="primary" onClick={submit} disabled={run.isPending || !text.trim()}>
            <Play />
            {t('code.query.run')}
          </Button>
        </div>
      </div>

      {run.isError ? (
        <ErrorState title={t('code.query.failed')} message={<span className="font-mono">{errorMessage(run.error, t)}</span>} />
      ) : run.data ? (
        run.data.rows.length === 0 ? (
          <EmptyState compact icon={<Table2 />} title={t('code.query.noRows')} />
        ) : (
          <div className="overflow-x-auto rounded-lg border bg-surface scrollbar-thin">
            <table className="w-full min-w-max text-left text-sm">
              <caption className="sr-only">{t('code.query.resultCaption', { count: run.data.rows.length })}</caption>
              <thead className="border-b bg-surface-2 text-xs text-fg-muted">
                <tr>
                  {run.data.columns.map((column) => (
                    <th key={column} scope="col" className="px-3 py-2 font-mono font-medium">
                      {column}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody className="divide-y">
                {run.data.rows.map((row, i) => (
                  <tr key={i} className="hover:bg-surface-2">
                    {row.map((cell, j) => (
                      <td key={j} className="px-3 py-1.5 align-top">
                        <Cell cell={cell} />
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )
      ) : (
        <EmptyState compact icon={<Table2 />} title={t('code.query.idleTitle')}>
          {t('code.query.idleBody')}
        </EmptyState>
      )}
    </div>
  )
}

/** Nodes become links to the symbol; scalars show as text. */
function Cell({ cell }: { cell: QueryCell }) {
  if (cell.type === 'NODE') {
    const value = cell.value as { label?: { value?: string }; properties?: { value?: Record<string, { value?: string }> } }
    const props = value.properties?.value ?? {}
    const key = props.entity_key?.value
    const name = props.name?.value ?? key ?? '?'
    return key ? (
      <Link to={symbolPath(key)} className="inline-flex items-center gap-1.5 font-mono text-accent hover:underline">
        <SymbolIcon kind={value.label?.value ?? ''} className="size-3.5" />
        {name}
        <span className="text-xs text-fg-muted">{props.path?.value?.split('/').pop()}</span>
      </Link>
    ) : (
      <span className="font-mono">{name}</span>
    )
  }
  if (cell.type === 'NULL' || cell.value === undefined || cell.value === null) return <span className="text-fg-subtle">—</span>
  return <span className="tabular font-mono">{typeof cell.value === 'object' ? JSON.stringify(cell.value) : String(cell.value)}</span>
}
