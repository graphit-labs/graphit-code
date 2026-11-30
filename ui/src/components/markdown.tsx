import type { ComponentProps } from 'react'
import { Link } from 'react-router'
import ReactMarkdown, { defaultUrlTransform, type Components } from 'react-markdown'
import rehypeSanitize, { defaultSchema } from 'rehype-sanitize'
import remarkFrontmatter from 'remark-frontmatter'
import remarkGfm from 'remark-gfm'
import { CodeView } from '@/features/code/CodeView'
import { citationRoute } from '@/lib/links'
import { cn } from '@/lib/utils'

// Live answers cite records with `graphit:` links; everything else keeps the safe defaults.
const schema = { ...defaultSchema, protocols: { ...defaultSchema.protocols, href: [...(defaultSchema.protocols?.href ?? []), 'graphit'] } }
const urlTransform = (url: string) => (url.startsWith('graphit:') ? url : defaultUrlTransform(url))

/**
 * Markdown for docs and memories: GitHub-flavoured, front matter hidden, raw HTML never rendered
 * (react-markdown escapes it, rehype-sanitize cleans the rest). `resolveLink` turns a relative
 * link into an app route when it points at another page; other links open in a new tab.
 */
export function Markdown({ children, resolveLink, className }: { children: string; resolveLink?: (href: string) => string | null; className?: string }) {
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
      return <CodeView code={source} path={`block.${match?.[1] ?? 'txt'}`} label={match?.[1] ?? 'code'} className="my-3 max-h-[28rem]" numbered={false} />
    },
    table: (props: ComponentProps<'table'>) => (
      <div className="my-3 overflow-x-auto scrollbar-thin">
        <table {...props} />
      </div>
    ),
  }
  return (
    <div className={cn('markdown', className)}>
      <ReactMarkdown remarkPlugins={[remarkGfm, remarkFrontmatter]} rehypePlugins={[[rehypeSanitize, schema]]} urlTransform={urlTransform} components={components}>
        {children}
      </ReactMarkdown>
    </div>
  )
}
