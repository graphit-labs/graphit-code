import { useState } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { GitBranch, GitCommitHorizontal, History, RefreshCw, Undo2 } from 'lucide-react'
import { listingKey, usePublish, type Listing } from '@/api/hub'
import { SectionTitle } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { CopyButton } from '@/components/ui/copy-button'
import { useToast } from '@/components/ui/toast'
import { KindBadge } from './kinds'
import { commitOf, publishError, type Branch } from './lib'

/**
 * A project's branches indexed from its repository: each branch points at its newest snapshot,
 * for the code index and the docs. Older snapshots stay published and can be made the latest
 * again by the publishing project.
 */
export function Branches({ branches, own }: { branches: Branch[]; own: boolean }) {
  const { t } = useTranslation()
  if (branches.length === 0) return null
  return (
    <section aria-labelledby="hub-branches" className="grid gap-3">
      <div>
        <SectionTitle id="hub-branches" count={branches.length}>
          {t('hub.branches.title')}
        </SectionTitle>
        <p className="text-sm text-fg-muted">{t('hub.branches.hint')}</p>
      </div>
      <Card>
        <ul className="divide-y" aria-label={t('hub.branches.list')}>
          {branches.map((branch) => (
            <li key={`${branch.producer}/${branch.id}`}>
              <BranchRow branch={branch} own={own} />
            </li>
          ))}
        </ul>
      </Card>
    </section>
  )
}

const kindsOf = (branch: Branch) => [branch.ast, branch.knowledge].filter((l): l is Listing => !!l)

function BranchRow({ branch, own }: { branch: Branch; own: boolean }) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  // The indexer publishes the docs first, then the code index: in between they point apart.
  const updating = !!branch.ast && !!branch.knowledge && branch.ast.latest !== branch.knowledge.latest
  return (
    <div className="grid gap-2 px-4 py-3">
      <div className="flex flex-wrap items-center gap-3">
        <GitBranch aria-hidden className="size-4 shrink-0 text-fg-subtle" />
        <span className="flex min-w-0 flex-1 basis-48 flex-wrap items-center gap-2">
          <span className="truncate font-medium">{branch.name}</span>
          {updating && (
            <Badge tone="warning">
              <RefreshCw />
              {t('hub.branches.updating')}
            </Badge>
          )}
        </span>
        <Button size="sm" variant="ghost" aria-expanded={open} onClick={() => setOpen(!open)}>
          <History />
          {open ? t('hub.branches.hideSnapshots') : t('hub.branches.showSnapshots', { count: branch.versions.length })}
        </Button>
      </div>
      <ul className="grid gap-1 text-sm" aria-label={t('hub.branches.latestOf', { branch: branch.name })}>
        {kindsOf(branch).map((listing) => {
          const ref = listing.latest ? `${branch.name}@${listing.latest}` : undefined
          const label = t(`hub.kind.${listing.artifact_type}`)
          return (
            <li key={listing.artifact_type} className="flex min-w-0 flex-wrap items-center gap-2">
              <KindBadge kind={listing.artifact_type} />
              <Link
                to={`/hub/catalog?item=${encodeURIComponent(listingKey(listing))}`}
                aria-label={`${label} ${ref ?? t('hub.share.noLatest')}`}
                className="min-w-0 break-all font-mono text-xs text-fg-muted hover:text-fg hover:underline"
              >
                {ref ?? t('hub.share.noLatest')}
              </Link>
            </li>
          )
        })}
      </ul>
      {updating && <p className="text-xs text-warning">{t('hub.branches.updatingHint')}</p>}
      {open && <Snapshots branch={branch} own={own} />}
    </div>
  )
}

function Snapshots({ branch, own }: { branch: Branch; own: boolean }) {
  const { t } = useTranslation()
  const kinds = kindsOf(branch)
  const [making, setMaking] = useState<string | null>(null)
  return (
    <div className="rounded-lg bg-surface-2/50 p-3">
      <ul className="grid gap-2" aria-label={t('hub.branches.snapshots', { branch: branch.name })}>
        {branch.versions.map((version) => {
          const has = kinds.filter((l) => l.versions.includes(version))
          const latestIn = kinds.filter((l) => l.latest === version)
          const commit = commitOf(branch, version)
          // Rolling back moves both kinds, so the snapshot must exist in both.
          const settable = own && has.length === kinds.length && latestIn.length < kinds.length
          return (
            <li key={version} aria-label={`${branch.name}@${version}`} className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
              <span className="flex min-w-0 flex-1 basis-48 flex-wrap items-center gap-2">
                <span className="break-all font-mono text-xs">
                  {branch.name}@{version}
                </span>
                {latestIn.length > 0 && latestIn.length === kinds.length ? (
                  <Badge tone="success">{t('hub.branches.latest')}</Badge>
                ) : (
                  latestIn.map((l) => (
                    <Badge key={l.artifact_type} tone="warning">
                      {t('hub.branches.latestIn', { kind: t(`hub.kind.${l.artifact_type}`) })}
                    </Badge>
                  ))
                )}
                {has.length < kinds.length && has.map((l) => <KindBadge key={l.artifact_type} kind={l.artifact_type} />)}
              </span>
              {commit && (
                <span className="flex min-w-0 items-center gap-1 font-mono text-xs text-fg-subtle">
                  <GitCommitHorizontal aria-hidden className="size-3.5 shrink-0" />
                  <span className="break-all">{t('hub.branches.commit', { commit })}</span>
                  <CopyButton value={commit} label={t('hub.branches.copyCommit')} />
                </span>
              )}
              {settable && (
                <Button size="sm" variant="secondary" onClick={() => setMaking(version)}>
                  <Undo2 />
                  {t('hub.branches.makeLatest')}
                </Button>
              )}
            </li>
          )
        })}
      </ul>
      {making && <MakeLatest branch={branch} version={making} onClose={() => setMaking(null)} />}
    </div>
  )
}

function MakeLatest({ branch, version, onClose }: { branch: Branch; version: string; onClose: () => void }) {
  const { t } = useTranslation()
  const { setLatest } = usePublish()
  const toast = useToast()
  const ref = `${branch.name}@${version}`
  // Docs first, then the code index: the same order a new snapshot is published in.
  const listings = [branch.knowledge, branch.ast].filter((l): l is Listing => !!l)
  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => !open && onClose()}
      tone="primary"
      title={t('hub.branches.makeLatestTitle', { ref })}
      impact={<p>{t('hub.branches.makeLatestImpact', { branch: branch.name })}</p>}
      confirmLabel={t('hub.branches.makeLatest')}
      pending={setLatest.isPending}
      onConfirm={() =>
        setLatest.mutate(
          { listings, version },
          {
            onSuccess: () => {
              toast({ tone: 'success', title: t('hub.branches.makeLatestDone', { ref }) })
              onClose()
            },
            onError: (error) => toast({ tone: 'danger', title: t('hub.branches.makeLatestFailed'), description: publishError(error, t) }),
          },
        )
      }
    />
  )
}
