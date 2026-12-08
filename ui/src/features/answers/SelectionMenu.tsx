import { useEffect, useState, type RefObject } from 'react'
import { useTranslation } from 'react-i18next'
import type { RefineIntent } from '@/api/schemas'
import { Button } from '@/components/ui/button'
import { sourceRange } from '@/lib/source-offsets'
import { INTENT_ICON } from './intents'

/** A selected passage of the document: its source text and UTF-16 offsets into the source. */
export type Passage = { text: string; start: number; end: number }

/**
 * Appears over a text selection in the rendered Answer and asks the agent to correct, clarify or
 * expand that passage, or to answer a question about it. The passage sent is the markdown source
 * the selection shows, located by the `data-src-*` offsets of the rendered elements.
 */
export function SelectionMenu({
  container,
  source,
  onPick,
}: {
  /** Positions the menu; holds the rendered markdown (`.markdown`). */
  container: RefObject<HTMLElement | null>
  source: string
  onPick: (intent: RefineIntent, passage: Passage) => void
}) {
  const { t } = useTranslation()
  const [picked, setPicked] = useState<{ passage: Passage; top: number; left: number } | null>(null)

  useEffect(() => {
    const element = container.current
    if (!element) return
    const update = () => {
      const root = element.querySelector('.markdown') ?? element
      const selection = window.getSelection()
      const range = sourceRange(root, source, selection)
      if (!range || !selection) {
        setPicked(null)
        return
      }
      const box = element.getBoundingClientRect()
      const rect = typeof Range.prototype.getBoundingClientRect === 'function' ? selection.getRangeAt(0).getBoundingClientRect() : undefined
      setPicked({
        passage: { text: source.slice(range.start, range.end), start: range.start, end: range.end },
        top: rect ? Math.max(0, rect.top - box.top) : 0,
        left: rect ? Math.max(0, rect.left - box.left) : 0,
      })
    }
    const collapse = () => {
      if (window.getSelection()?.isCollapsed) setPicked(null)
    }
    element.addEventListener('mouseup', update)
    element.addEventListener('keyup', update)
    document.addEventListener('selectionchange', collapse)
    return () => {
      element.removeEventListener('mouseup', update)
      element.removeEventListener('keyup', update)
      document.removeEventListener('selectionchange', collapse)
    }
  }, [container, source])

  if (!picked) return null
  return (
    <div
      role="toolbar"
      aria-label={t('answers.selection.label')}
      // Keep the selection while a button is pressed.
      onMouseDown={(event) => event.preventDefault()}
      style={{ top: picked.top, left: picked.left }}
      className="absolute z-20 flex -translate-y-full gap-0.5 rounded-lg border bg-surface p-1 shadow-lg motion-safe:animate-pop-in"
    >
      {(['correct', 'clarify', 'expand', 'ask'] as const).map((intent) => {
        const Icon = INTENT_ICON[intent]
        return (
          <Button
            key={intent}
            size="sm"
            variant="ghost"
            onClick={() => {
              onPick(intent, picked.passage)
              setPicked(null)
            }}
          >
            <Icon aria-hidden />
            {t(`answers.intent.${intent}`)}
          </Button>
        )
      })}
    </div>
  )
}
