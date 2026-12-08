import type { ComponentProps, ReactNode } from 'react'
import { Link } from 'react-router'
import ReactMarkdown, { defaultUrlTransform, type Components } from 'react-markdown'
import rehypeSanitize, { defaultSchema } from 'rehype-sanitize'
import remarkFrontmatter from 'remark-frontmatter'
import remarkGfm from 'remark-gfm'
import { CodeView } from '@/features/code/CodeView'
import { citationRoute } from '@/lib/links'
import { rehypeSourceOffsets } from '@/lib/source-offsets'
import { cn } from '@/lib/utils'

// Live answers cite records with `graphit:` links; everything else keeps the safe defaults.
const schema = { ...defaultSchema, protocols: { ...defaultSchema.protocols, href: [...(defaultSchema.protocols?.href ?? []), 'graphit'] } }
const urlTransform = (url: string) => (url.startsWith('graphit:') ? url : defaultUrlTransform(url))

/**
 * Markdown for docs and memories: GitHub-flavoured, front matter hidden, raw HTML never rendered
 * (react-markdown escapes it, rehype-sanitize cleans the rest). `resolveLink` turns a relative
 * link into an app route when it points at another page; other links open in a new tab.
 */
export function Markdown({
  children,
  resolveLink,
  className,
  sourceOffsets = false,
}: {
  children: string
  resolveLink?: (href: string) => string | null
  className?: string
  /** Mark each element with the source range it came from (`data-src-start`/`data-src-end`). */
  sourceOffsets?: boolean
}) {
  const components: Components = {
    a: ({ href = '', children: label, node: _node, ...props }) => {
      const internal = citationRoute(href) ?? resolveLink?.(href)
      if (internal) return <Link to={internal}>{label}</Link>
      if (href.startsWith('#')) return <a href={href} {...props}>{label}</a>
      if (href.startsWith('graphit:')) return <span>{label}</span>
      return (
        <a href={href} target="_blank" rel="noreferrer noopener" {...props}>
          {label}
        </a>
      )
    },
    pre: ({ children: inner }) => <>{inner}</>,
    code: ({ className: language, children: text, node: _node, ...props }) => {
      const source = String(text ?? '')
      const match = /language-(\w+)/.exec(language ?? '')
      // Fenced blocks have a language or span lines; everything else is inline code.
      if (!match && !source.includes('\n')) return <code {...props}>{text}</code>
      const block = <CodeView code={source} path={`block.${match?.[1] ?? 'txt'}`} label={match?.[1] ?? 'code'} className="my-3 max-h-[28rem]" numbered={false} />
      const range = props as { 'data-src-start'?: string; 'data-src-end'?: string }
      if (!range['data-src-start']) return block
      return (
        <div data-src-start={range['data-src-start']} data-src-end={range['data-src-end']}>
          {block}
        </div>
      )
    },
    table: (props: ComponentProps<'table'>) => (
      <div className="my-3 overflow-x-auto scrollbar-thin">
        <table {...props} />
      </div>
    ),
  }
  return (
    <div className={cn('markdown', className)}>
      <ReactMarkdown remarkPlugins={[remarkGfm, remarkFrontmatter]} rehypePlugins={sourceOffsets ? [[rehypeSanitize, schema], rehypeSourceOffsets] : [[rehypeSanitize, schema]]} urlTransform={urlTransform} components={components}>
        {children}
      </ReactMarkdown>
    </div>
  )
}

/** Elements an inline excerpt keeps; every other element gives way to its text. */
const INLINE_ELEMENTS = ['strong', 'em', 'del', 'code', 'p', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'li', 'blockquote', 'td', 'th', 'dt', 'dd', 'br', 'img']
/** A block flattened into the line, with a space so it does not run into the next one. */
const flattened = ({ children }: { children?: ReactNode }) => <>{children} </>
const inlineComponents: Components = {
  p: flattened,
  h1: flattened,
  h2: flattened,
  h3: flattened,
  h4: flattened,
  h5: flattened,
  h6: flattened,
  li: flattened,
  blockquote: flattened,
  td: flattened,
  th: flattened,
  dt: flattened,
  dd: flattened,
  br: () => ' ',
  img: ({ alt }) => alt ?? null,
  code: ({ children: text }) => <code className="rounded-sm bg-surface-2 px-1 font-mono text-[0.875em]">{text}</code>,
}

/**
 * A short markdown excerpt (a search hit's snippet) on one line: emphasis and inline code keep
 * their look, headings, lists, tables and code blocks flatten to their text, links and images
 * to their label, and raw HTML is never rendered (react-markdown escapes it, rehype-sanitize
 * cleans the rest). Safe inside a link: it renders no anchors or blocks.
 */
export function InlineMarkdown({ children, className }: { children: string; className?: string }) {
  return (
    <span className={className}>
      <ReactMarkdown
        remarkPlugins={[remarkGfm, remarkFrontmatter]}
        rehypePlugins={[[rehypeSanitize, schema]]}
        allowedElements={INLINE_ELEMENTS}
        unwrapDisallowed
        components={inlineComponents}
      >
        {children}
      </ReactMarkdown>
    </span>
  )
}
