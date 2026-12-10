import { useTranslation } from 'react-i18next'
import { useMeshWrite, type DeclarationSide, type MeshDeleteInput, type MeshKind, type MeshSaveInput, type MeshWriteSelection } from '@/api/mesh'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'

/** An example identity per kind, shown as the placeholder of the identity field. */
export const IDENTITY_EXAMPLES: Record<MeshKind | 'alias', string> = {
  http: 'GET /orders/{id}',
  grpc: 'orders.v1.Orders/Get',
  graphql: 'query.order',
  topic: 'kafka:orders',
  package: 'npm:@acme/client',
  database: 'sql:orders',
  resource: 'postgres://orders-db/orders',
  alias: 'orders.internal',
}

/** Sides whose entries carry a kind. */
export const sideHasKind = (side: DeclarationSide) => side !== 'alias'

/**
 * Saves and deletes declarations in a project's `.graphit/mesh.yaml`, with a toast on success.
 * Both resolve to null when the write succeeded, else to the error in words (also toasted,
 * unless `quiet`: a form shows it in place).
 */
export function useDeclare() {
  const { t } = useTranslation()
  const toast = useToast()
  const { save, remove } = useMeshWrite()
  const done = (key: 'saved' | 'deleted') => (written: { file?: string }) => {
    toast({ title: t(`mesh.declarations.${key}`, { file: written.file ?? DECLARATIONS_FILE }) })
    return null
  }
  const failed = (quiet: boolean) => (error: unknown) => {
    const message = errorMessage(error, t)
    if (!quiet) toast({ tone: 'danger', title: t('mesh.declarations.failed'), description: message })
    return message
  }
  return {
    pending: save.isPending || remove.isPending,
    save: (selection: MeshWriteSelection, input: MeshSaveInput, quiet = false): Promise<string | null> =>
      save.mutateAsync({ selection, input }).then(done('saved'), failed(quiet)),
    remove: (selection: MeshWriteSelection, input: MeshDeleteInput, quiet = false): Promise<string | null> =>
      remove.mutateAsync({ selection, input }).then(done('deleted'), failed(quiet)),
  }
}

export const DECLARATIONS_FILE = '.graphit/mesh.yaml'
