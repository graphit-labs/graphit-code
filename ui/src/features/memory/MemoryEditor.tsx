import { useState, type FormEvent } from 'react'
import { useNavigate } from 'react-router'
import { useTranslation } from 'react-i18next'
import { useMemoryWrite, type MemoryDraft, type MemoryScope } from '@/api/queries'
import { memoryClass, type Memory } from '@/api/schemas'
import { Button } from '@/components/ui/button'
import { Dialog, DialogBody, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input, Textarea } from '@/components/ui/input'
import { Field } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Checkbox } from '@/components/ui/switch'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'

/** Create or edit a memory. Tags are typed as a comma-separated list. */
export function MemoryEditor({ scope, memory, open, onOpenChange }: { scope: MemoryScope; memory?: Memory; open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation()
  const { create, update } = useMemoryWrite(scope)
  const toast = useToast()
  const navigate = useNavigate()
  const [title, setTitle] = useState(memory?.title ?? '')
  const [body, setBody] = useState(memory?.body ?? '')
  const [classification, setClassification] = useState<string>(memory?.attributes.classification ?? 'none')
  const [mandatory, setMandatory] = useState(memory?.attributes.mandatory ?? false)
  const [important, setImportant] = useState(memory?.attributes.important ?? false)
  const [tags, setTags] = useState(memory?.tags.join(', ') ?? '')
  const [touched, setTouched] = useState(false)
  const pending = create.isPending || update.isPending
  const missing = { title: !title.trim(), body: !body.trim() }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    setTouched(true)
    if (missing.title || missing.body) return
    const draft: MemoryDraft = {
      title: title.trim(),
      body,
      classification: classification === 'none' ? undefined : (classification as MemoryDraft['classification']),
      mandatory,
      important,
      tags: [...new Set(tags.split(',').map((tag) => tag.trim()).filter(Boolean))],
    }
    const done = (id: string) => {
      onOpenChange(false)
      toast({ tone: 'success', title: t(memory ? 'memory.editor.saved' : 'memory.editor.created'), description: draft.title })
      if (!memory) navigate(`/memory/${scope}/${id}`)
    }
    const failed = (error: unknown) => toast({ tone: 'danger', title: t('memory.editor.failed'), description: errorMessage(error, t) })
    if (memory) update.mutate({ id: memory.id, ...draft }, { onSuccess: () => done(memory.id), onError: failed })
    else create.mutate(draft, { onSuccess: (result) => done(result.id), onError: failed })
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-2xl">
        <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col" noValidate>
          <DialogHeader>
            <DialogTitle>{t(memory ? 'memory.editor.editTitle' : 'memory.editor.newTitle')}</DialogTitle>
            <DialogDescription>{t(`memory.editor.scope.${scope}`)}</DialogDescription>
          </DialogHeader>
          <DialogBody className="grid gap-4">
            <Field id="memory-title-input" label={t('memory.editor.title')} error={touched && missing.title ? t('memory.editor.required') : undefined}>
              <Input id="memory-title-input" value={title} onChange={(e) => setTitle(e.target.value)} aria-invalid={touched && missing.title} autoFocus />
            </Field>
            <Field id="memory-body-input" label={t('memory.editor.body')} hint={t('memory.editor.bodyHint')} error={touched && missing.body ? t('memory.editor.required') : undefined}>
              <Textarea id="memory-body-input" value={body} onChange={(e) => setBody(e.target.value)} rows={8} aria-invalid={touched && missing.body} className="font-mono text-sm" />
            </Field>
            <div className="grid gap-4 sm:grid-cols-2">
              <Field id="memory-class-input" label={t('memory.classification')}>
                <Select value={classification} onValueChange={setClassification}>
                  <SelectTrigger id="memory-class-input">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="none">{t('memory.noKind')}</SelectItem>
                    {memoryClass.options.map((c) => (
                      <SelectItem key={c} value={c}>
                        {t(`memory.class.${c}`)}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </Field>
              <Field id="memory-tags-input" label={t('memory.tags')} hint={t('memory.editor.tagsHint')}>
                <Input id="memory-tags-input" value={tags} onChange={(e) => setTags(e.target.value)} />
              </Field>
            </div>
            <fieldset className="grid gap-3">
              <legend className="sr-only">{t('memory.markers')}</legend>
              <label className="flex items-start gap-3 pointer-coarse:min-h-11">
                <Checkbox checked={mandatory} onCheckedChange={(v) => setMandatory(v === true)} className="mt-0.5" />
                <span>
                  <span className="font-medium">{t('memory.marker.mandatory')}</span>
                  <span className="block text-sm text-fg-muted">{t('memory.editor.mandatoryHint')}</span>
                </span>
              </label>
              <label className="flex items-start gap-3 pointer-coarse:min-h-11">
                <Checkbox checked={important} onCheckedChange={(v) => setImportant(v === true)} className="mt-0.5" />
                <span>
                  <span className="font-medium">{t('memory.marker.important')}</span>
                  <span className="block text-sm text-fg-muted">{t('memory.editor.importantHint')}</span>
                </span>
              </label>
            </fieldset>
          </DialogBody>
          <DialogFooter>
            <Button type="button" variant="secondary" onClick={() => onOpenChange(false)}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" disabled={pending}>
              {t(memory ? 'common.save' : 'memory.editor.create')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
