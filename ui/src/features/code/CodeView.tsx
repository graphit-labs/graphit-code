import { useEffect, useRef } from 'react'
import { Highlight, type PrismTheme } from 'prism-react-renderer'
import { cn } from '@/lib/utils'

// Token colours come from the design tokens, so the code follows the app theme.
const theme: PrismTheme = {
  plain: { color: 'var(--fg)', backgroundColor: 'transparent' },
  styles: [
    { types: ['comment', 'prolog', 'doctype', 'cdata'], style: { color: 'var(--syn-comment)', fontStyle: 'italic' } },
    { types: ['keyword', 'boolean', 'important', 'atrule', 'selector'], style: { color: 'var(--syn-keyword)' } },
    { types: ['string', 'char', 'attr-value', 'regex', 'template-string'], style: { color: 'var(--syn-string)' } },
    { types: ['number', 'constant', 'symbol', 'lifetime-annotation'], style: { color: 'var(--syn-number)' } },
    { types: ['function', 'function-definition', 'macro'], style: { color: 'var(--syn-function)' } },
    { types: ['class-name', 'builtin', 'type-definition', 'namespace', 'attr-name', 'tag'], style: { color: 'var(--syn-type)' } },
    { types: ['punctuation', 'operator'], style: { color: 'var(--syn-punct)' } },
  ],
}

const LANGUAGE: Record<string, string> = {
  rs: 'rust',
  ts: 'typescript',
  tsx: 'tsx',
  js: 'javascript',
  jsx: 'jsx',
  py: 'python',
  go: 'go',
  json: 'json',
  yaml: 'yaml',
  yml: 'yaml',
  md: 'markdown',
  c: 'c',
  h: 'c',
  cpp: 'cpp',
  swift: 'swift',
  kt: 'kotlin',
}

const NAMES = new Set(Object.values(LANGUAGE))

/** Prism language for a file path or a fenced block's language name. */
function languageOf(path: string): string {
  const ext = path.split('.').pop()?.toLowerCase() ?? ''
  return LANGUAGE[ext] ?? (NAMES.has(ext) ? ext : 'clike')
}

/**
 * Read-only source with line numbers. The symbol's lines are highlighted and scrolled into view.
 * Long lines scroll inside the block, never the page.
 */
export function CodeView({
  code,
  path,
  firstLine = 1,
  highlight,
  label,
  className,
  numbered = true,
}: {
  code: string
  path: string
  firstLine?: number
  highlight?: { start: number; end: number }
  label: string
  className?: string
  /** Line numbers in a gutter; off for short snippets in prose. */
  numbered?: boolean
}) {
  const scroller = useRef<HTMLDivElement>(null)
  const target = useRef<HTMLDivElement>(null)

  useEffect(() => {
    const box = scroller.current
    const line = target.current
    if (!box || !line) return
    box.scrollTop = Math.max(0, line.offsetTop - 48)
  }, [code, highlight?.start])

  return (
    <div
      ref={scroller}
      role="region"
      aria-label={label}
      tabIndex={0}
      className={cn('relative overflow-auto rounded-lg border bg-code-bg font-mono text-[0.8125rem] leading-5 scrollbar-thin', className)}
    >
      <Highlight code={code.replace(/\n$/, '')} language={languageOf(path)} theme={theme}>
        {({ tokens, getLineProps, getTokenProps }) => (
          <pre className="min-w-max py-2">
            {tokens.map((line, i) => {
              const number = firstLine + i
              const inRange = !!highlight && number >= highlight.start && number <= highlight.end
              const { className: lineClass, ...lineProps } = getLineProps({ line })
              return (
                <div
                  key={i}
                  ref={highlight && number === highlight.start ? target : undefined}
                  {...lineProps}
                  className={cn(lineClass, 'flex', inRange && 'bg-code-highlight')}
                >
                  {numbered && (
                  <span
                    aria-hidden
                    className={cn(
                      'sticky left-0 w-12 shrink-0 select-none border-r bg-code-bg pr-3 text-right tabular text-code-line',
                      inRange && 'border-r-accent bg-code-highlight text-fg-muted',
                    )}
                  >
                    {number}
                  </span>
                  )}
                  <span className="pl-4 pr-6">
                    {line.map((token, key) => (
                      <span key={key} {...getTokenProps({ token })} />
                    ))}
                    {line.length === 1 && line[0]!.empty ? '\n' : null}
                  </span>
                </div>
              )
            })}
          </pre>
        )}
      </Highlight>
    </div>
  )
}
