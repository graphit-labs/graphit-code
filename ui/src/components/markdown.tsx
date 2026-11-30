import type { ComponentProps } from 'react'
import { Link } from 'react-router'
import ReactMarkdown, { type Components } from 'react-markdown'
import rehypeSanitize from 'rehype-sanitize'
import remarkFrontmatter from 'remark-frontmatter'
import remarkGfm from 'remark-gfm'
import { CodeView } from '@/features/code/CodeView'
import { cn } from '@/lib/utils'

/**
 * Markdown for docs and memories: GitHub-flavoured, front matter hidden, raw HTML never rendered
 * (react-markdown escapes it, rehype-sanitize cleans the rest). `resolveLink` turns a relative
 * link into an app route when it points at another page; other links open in a new tab.
 */
export function Markdown({ children, resolveLink, className }: { children: string; resolveLink?: (href: string) => string | null; className?: string }) {
  const components: Components = {
    a: ({ href = '', children: label, node: _node, ...props }) => {
      const internal = resolveLink?.(href)
      if (internal) return <Link to={internal}>{label}</Link>
      if (href.startsWith('#')) return <a href={href} {...props}>{label}</a>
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
      <ReactMarkdown remarkPlugins={[remarkGfm, remarkFrontmatter]} rehypePlugins={[rehypeSanitize]} components={components}>
        {children}
      </ReactMarkdown>
    </div>
  )
}
