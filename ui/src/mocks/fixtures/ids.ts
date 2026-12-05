// Canonical 26-character ULIDs, as the daemon emits them.
export const PROJECT = {
  code: '01JC0Z8K3V9Q6T2M4N5P7R8S9A',
  broker: '01JC0Z9A1B2C3D4E5F6G7H8J9K',
  docs: '01JC1A2B3C4D5E6F7G8H9JAKBM',
  mobile: '01JC1B7N8P9Q0R1S2T3V4W5X6Y',
}

export const ACTOR = {
  claude: '01JB4QK2H7Z9M3X5C8V1N6R0TA',
  codex: '01JB4QM8W2E6R0T4Y7U1I5O9PB',
  human: '01JB4QP3A6S9D2F5G8H1J4K7LC',
}

export const SESSION = {
  ui: '01JD8ZQ1W2E3R4T5Y6U7I8O9PA',
  mysql: '01JD8ZR2A3S4D5F6G7H8J9K0LB',
  vulkan: '01JD8ZS3Z4X5C6V7B8N9M0Q1WC',
  s3: '01JD7XA1B2C3D4E5F6G7H8J9KD',
  json: '01JD6WB2C3D4E5F6G7H8J9K0LE',
}

const BASE = 1764500000000 // 2025-11-30T10:53:20Z; fixtures are shifted to "now" at load.
export const SHIFT = Date.now() - BASE
export const at = (minutesAgo: number) => BASE + SHIFT - minutesAgo * 60_000
export const ns = (minutesAgo: number) => `${at(minutesAgo)}000000`

/** The actor map the daemon sends next to replies that mention these ids. */
export const ACTORS = {
  [ACTOR.claude]: { name: 'Local agents', kind: 'agent' },
  [ACTOR.codex]: { name: 'Actor 9PB0', kind: 'unknown' },
  [ACTOR.human]: { name: 'ana.souza', kind: 'person' },
} as const
