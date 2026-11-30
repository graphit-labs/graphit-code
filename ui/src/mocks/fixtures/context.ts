import { ACTOR, PROJECT, ns } from './ids'

// Now-snapshot memory and knowledge items (project_now.rs), keyed by project.
export const memories: Record<string, Array<{ id: string; title: string; updated_by: string; updated_at: string }>> = {
  [PROJECT.code]: [
    { id: '01JF1M0A1B2C3D4E5F6G7H8J9K', title: 'One cargo build at a time; CARGO_BUILD_JOBS=8', updated_by: ACTOR.claude, updated_at: ns(35) },
    { id: '01JF1M1B2C3D4E5F6G7H8J9K0L', title: 'Fonts are self-hosted: the UI must work offline', updated_by: ACTOR.claude, updated_at: ns(95) },
    { id: '01JF1M2C3D4E5F6G7H8J9K0L1M', title: 'Prefer mature crates over hand-rolled code', updated_by: ACTOR.human, updated_at: ns(60 * 6) },
    { id: '01JF1M3D4E5F6G7H8J9K0L1M2N', title: 'Use lossless JSON for 64-bit ids', updated_by: ACTOR.claude, updated_at: ns(60 * 26) },
    { id: '01JF1M4E5F6G7H8J9K0L1M2N3P', title: 'AST search defaults to hybrid; semantic needs the embedding model', updated_by: ACTOR.codex, updated_at: ns(60 * 50) },
  ],
  [PROJECT.broker]: [
    { id: '01JF2M0A1B2C3D4E5F6G7H8J9K', title: 'Grants are last-write-wins; no ETags', updated_by: ACTOR.claude, updated_at: ns(80) },
  ],
}

export const knowledge: Record<string, Array<{ slug: string; title: string; updated_at: string | null }>> = {
  [PROJECT.code]: [
    { slug: 'Architecture', title: 'Architecture', updated_at: ns(60 * 2) },
    { slug: 'Troubleshooting', title: 'Troubleshooting', updated_at: ns(60 * 9) },
    { slug: 'MCP-setup', title: 'Connect an agent over MCP', updated_at: ns(60 * 30) },
    { slug: 'Authorization', title: 'Authorization and Broker grants', updated_at: ns(60 * 24 * 3) },
  ],
}
