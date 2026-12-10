// @vitest-environment node
import { describe, expect, it } from 'vitest'
import { ApiError } from '@/api/client'
import { externalSlug, isEmptyMeshFile, meshFile, meshFileResponse, meshLookup } from '@/api/mesh'
import { conflictOf, onServer, parseCandidates, parseEvidence, targetInput } from './editing'

describe('mesh write helpers', () => {
  it('read the systems a conflict names, with or without a name', () => {
    const message =
      '`stripe-api` may already be registered as Stripe API (external:stripe, external); payments (01J0000000000000000000PAYS, project). Point at that system instead, or if you checked and it is a different system, repeat the call with its id in `confirm_distinct`.'
    expect(parseCandidates(message)).toEqual([
      { id: 'external:stripe', node: 'external', name: 'Stripe API' },
      { id: '01J0000000000000000000PAYS', node: 'project', name: 'payments' },
    ])
    expect(parseCandidates('`inventory` names 2 systems: 01J0000000000000000000NVTY (project); resource:postgres://inv (resource). Pass the id.')).toEqual([
      { id: '01J0000000000000000000NVTY', node: 'project' },
      { id: 'resource:postgres://inv', node: 'resource' },
    ])
    expect(parseCandidates('No registered system is named `x`. Similar: inventory (01J0000000000000000000NVTY, project). Use one of their ids.')).toEqual([
      { id: '01J0000000000000000000NVTY', node: 'project', name: 'inventory' },
    ])
    expect(parseCandidates('No registered system is named `x`. Use one of their ids.')).toEqual([])
  })

  it('treat only the codes that name systems as conflicts, confirmable when they end in _conflicts', () => {
    const conflict = conflictOf(new ApiError(409, 'external_conflicts', '`Stripe API` may already be registered as Stripe (external:stripe, external).'))
    expect(conflict).toMatchObject({ code: 'external_conflicts', confirmable: true, candidates: [{ id: 'external:stripe', node: 'external', name: 'Stripe' }] })
    expect(conflictOf(new ApiError(409, 'target_ambiguous', 'x'))?.confirmable).toBe(false)
    // Without a server message, the text is empty rather than the code in words.
    expect(conflictOf(new ApiError(409, 'alias_taken'))?.message).toBe('')
    expect(conflictOf(new ApiError(400, 'invalid_identity', 'bad'))).toBeUndefined()
    expect(conflictOf(new Error('boom'))).toBeUndefined()
  })

  it('move a resource to the server chosen instead, keeping its database', () => {
    expect(onServer('postgres://payments_database/reports', 'resource:postgres://payments-db')).toBe('postgres://payments-db/reports')
    expect(onServer('redis://cache-2', 'resource:redis://cache-1')).toBe('redis://cache-1')
    expect(onServer('postgres://local/x', 'resource:postgres://local/orders@01JX')).toBe('postgres://local/orders')
  })

  it('read evidence as path, path:line or path:line-end', () => {
    expect(parseEvidence('  ')).toBeUndefined()
    expect(parseEvidence('src/a.ts')).toEqual({ path: 'src/a.ts' })
    expect(parseEvidence('src/a.ts:12')).toEqual({ path: 'src/a.ts', line: 12 })
    expect(parseEvidence('src/a.ts:12-20')).toEqual({ path: 'src/a.ts', line: 12, end_line: 20 })
  })

  it('send a chosen target by id, with the name of a project not installed here', () => {
    expect(targetInput({ id: 'external:stripe', name: 'Stripe', node: 'external', mapped: true })).toEqual({ target: 'external:stripe' })
    expect(targetInput({ id: '01JREMOTE000000000000000000', name: 'mailer', node: 'project', mapped: false, remote: true })).toEqual({ target: '01JREMOTE000000000000000000', target_name: 'mailer' })
  })

  it('write an outside system id the way the daemon does', () => {
    expect(externalSlug('Stripe API')).toBe('stripe-api')
    expect(externalSlug('external:Acme  Partner!')).toBe('acme-partner')
    expect(externalSlug('  --  ')).toBe('')
  })
})

describe('mesh file and lookup shapes', () => {
  it('default omitted fields of a mesh file and its entries', () => {
    const parsed = meshFileResponse.parse({
      format: 'graphit.mesh.file/v1',
      system: { id: 'p', name: 'p' },
      version: 'main',
      mesh: { consumes: [{ kind: 'http', identity: 'GET /x', target: { external: 'stripe' } }] },
    })
    expect(parsed.file).toBe('.graphit/mesh.yaml')
    expect(parsed.mesh).toMatchObject({ aliases: [], provides: [], externals: [] })
    expect(parsed.mesh.consumes[0]).toMatchObject({ origin: 'agent', evidence: [] })
    expect(isEmptyMeshFile(parsed.mesh)).toBe(false)
    // A description and aliases alone record no relation yet.
    expect(isEmptyMeshFile(meshFile.parse({ description: 'x', aliases: ['y'] }))).toBe(true)
  })

  it('read lookup matches, exact or similar', () => {
    const lookup = meshLookup.parse({ format: 'graphit.mesh.lookup/v1', query: 'pay', systems: [{ id: 'p', node: 'project', name: 'payments', mapped: false, match: 'similar' }] })
    expect(lookup.systems[0]).toMatchObject({ aliases: [], match: 'similar', mapped: false })
    expect(meshLookup.safeParse({ ...lookup, systems: [{ ...lookup.systems[0], match: 'maybe' }] }).success).toBe(false)
  })
})
