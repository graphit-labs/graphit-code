import { useId, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Collapsible } from 'radix-ui'
import { Search, SlidersHorizontal } from 'lucide-react'
import { DEFAULT_SEARCH, type SearchSettings, useCapabilities } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { store } from '@/lib/utils'
import { SETTINGS_KEY as KEY } from './settings'

/**
 * One search box. "Smart" (hybrid) is the default; the mode, result count, metric and rerank
 * live under Advanced for people who need them.
 */
export function SearchBar({
  query,
  onSearch,
  settings,
  onSettings,
}: {
  query: string
  onSearch: (query: string) => void
  settings: SearchSettings
  onSettings: (settings: SearchSettings) => void
}) {
  const { t } = useTranslation()
  const uid = useId()
  const caps = useCapabilities()
  const semantic = caps.data?.features.semantic_search !== false
  const [text, setText] = useState(query)
  const [advanced, setAdvanced] = useState(false)
  const changed = JSON.stringify(settings) !== JSON.stringify(DEFAULT_SEARCH)

  // Follow outside changes (palette, back button) without an effect.
  const [seen, setSeen] = useState(query)
  if (seen !== query) {
    setSeen(query)
    setText(query)
  }

  const update = (patch: Partial<SearchSettings>) => {
    const next = { ...settings, ...patch }
    store(KEY, JSON.stringify(next))
    onSettings(next)
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    onSearch(text.trim())
  }

  return (
    <Collapsible.Root open={advanced} onOpenChange={setAdvanced}>
      <form role="search" onSubmit={submit} className="flex gap-2">
        <div className="relative min-w-0 flex-1">
          <Search aria-hidden className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
          <Input
            type="search"
            value={text}
            onChange={(e) => setText(e.target.value)}
            placeholder={t('code.placeholder')}
            aria-label={t('code.searchLabel')}
            className="h-10 pl-9 pointer-coarse:h-11"
            autoComplete="off"
            spellCheck={false}
          />
        </div>
        <Collapsible.Trigger asChild>
          <Button variant="ghost" size="lg" className="px-2.5 sm:px-3" aria-label={t('code.advanced')}>
            <SlidersHorizontal />
            <span className="hidden sm:inline">{t('code.advanced')}</span>
            {changed && <span aria-hidden className="size-1.5 rounded-full bg-accent" />}
          </Button>
        </Collapsible.Trigger>
        <Button type="submit" variant="primary" size="lg" className="hidden sm:inline-flex">
          {t('code.search')}
        </Button>
      </form>
      <Collapsible.Content className="mt-2 grid gap-4 rounded-lg border bg-surface p-4 sm:grid-cols-2 lg:grid-cols-4">
        <div className="grid gap-1.5">
          <Label htmlFor={`${uid}-mode`}>{t('code.mode')}</Label>
          <Select value={settings.mode} onValueChange={(v) => update({ mode: v as SearchSettings['mode'] })}>
            <SelectTrigger id={`${uid}-mode`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="hybrid">{t('code.modes.hybrid')}</SelectItem>
              <SelectItem value="fts">{t('code.modes.fts')}</SelectItem>
              <SelectItem value="semantic" disabled={!semantic}>
                {t('code.modes.semantic')}
              </SelectItem>
            </SelectContent>
          </Select>
          <p className="text-xs text-fg-muted">{t(`code.modeHelp.${settings.mode}`, { defaultValue: '' })}</p>
        </div>
        <div className="grid content-start gap-1.5">
          <Label htmlFor={`${uid}-k`}>{t('code.results')}</Label>
          <Select value={String(settings.k)} onValueChange={(v) => update({ k: Number(v) })}>
            <SelectTrigger id={`${uid}-k`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {[10, 20, 50].map((k) => (
                <SelectItem key={k} value={String(k)}>
                  {k}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="grid content-start gap-1.5">
          <Label htmlFor={`${uid}-metric`}>{t('code.metric')}</Label>
          <Select value={settings.metric} onValueChange={(v) => update({ metric: v as SearchSettings['metric'] })} disabled={settings.mode === 'fts'}>
            <SelectTrigger id={`${uid}-metric`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="cosine">{t('code.metrics.cosine')}</SelectItem>
              <SelectItem value="l2">{t('code.metrics.l2')}</SelectItem>
              <SelectItem value="dot">{t('code.metrics.dot')}</SelectItem>
            </SelectContent>
          </Select>
        </div>
        <div className="grid content-start gap-1.5">
          <Label htmlFor={`${uid}-rerank`}>{t('code.rerank')}</Label>
          <div className="flex min-h-8 items-center gap-2">
            <Select value={settings.rerank} onValueChange={(v) => update({ rerank: v as SearchSettings['rerank'] })}>
              <SelectTrigger id={`${uid}-rerank`} className="w-auto min-w-36">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="config">{t('code.rerankModes.config')}</SelectItem>
                <SelectItem value="on">{t('code.rerankModes.on')}</SelectItem>
                <SelectItem value="off">{t('code.rerankModes.off')}</SelectItem>
              </SelectContent>
            </Select>
            <span className="text-sm text-fg-muted">{t('code.rerankHelp')}</span>
          </div>
        </div>
        {changed && (
          <div className="sm:col-span-2 lg:col-span-4">
            <Button
              variant="link"
              size="sm"
              onClick={() => {
                store(KEY, JSON.stringify(DEFAULT_SEARCH))
                onSettings(DEFAULT_SEARCH)
              }}
            >
              {t('code.resetSettings')}
            </Button>
          </div>
        )}
      </Collapsible.Content>
    </Collapsible.Root>
  )
}
