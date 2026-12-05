import type { SessionRecord, TaskRecord } from '@/api/schemas'
import { ACTOR, PROJECT, SESSION, at } from './ids'

/*
 * Task and session records in the shape of /api/tasks/get (task_protocol/output.rs).
 * Optional fields are omitted when empty, as the daemon does.
 */

type Task = TaskRecord & { project: string }
type Session = Omit<SessionRecord, 'tasks'> & { project: string }

let seq = 0
const tid = (prefix: string) => `01JE${prefix}${String(++seq).padStart(4, '0')}QRSTVWXYZ01234567`.slice(0, 26)

function task(
  session: string,
  project: string,
  title: string,
  extra: Partial<TaskRecord> & { minutes: number },
): Task {
  const { minutes, ...rest } = extra
  const created = at(minutes + 600)
  return {
    kind: 'task',
    project,
    id: tid('T'),
    session_id: session,
    title,
    task_type: 'implementation',
    priority: 2,
    status: 'open',
    depends_on: [],
    flagged: false,
    ready: true,
    created_at: created,
    updated_at: at(minutes),
    acceptance: [],
    references: [],
    revision: 1,
    history: [{ at: created, actor: ACTOR.claude, kind: 'created' }],
    comments: [],
    ...rest,
  }
}

export const sessions: Session[] = [
  {
    kind: 'session',
    project: PROJECT.code,
    id: SESSION.ui,
    title: 'New web UI for graphit-code',
    description:
      'Replace the old observatory UI with a responsive React app: Now as the home page, one Work area, a search-first Code explorer, and bilingual text.',
    strategy:
      'Prototype the design system and four key screens on mock data first, review in the browser, then wire the real endpoints screen by screen.',
    status: 'in_progress',
    owner: ACTOR.claude,
    progress: {
      summary: 'Shell, tokens and the Now page are working on MSW fixtures.',
      next_step: 'Build the Code screen: search, symbol source and callers side by side.',
      at: at(4),
    },
    references: [],
    revision: 9,
    created_at: at(60 * 26),
    updated_at: at(4),
    history: [
      { at: at(60 * 26), actor: ACTOR.claude, kind: 'created' },
      { at: at(60 * 3), actor: ACTOR.claude, kind: 'updated', fields_changed: ['progress'] },
      { at: at(4), actor: ACTOR.claude, kind: 'updated', fields_changed: ['progress'] },
    ],
  },
  {
    kind: 'session',
    project: PROJECT.code,
    id: SESSION.mysql,
    title: 'Wire the Broker MySQL store',
    description: 'Keep MySQL as the Broker store and connect graphit-code to it through the broker client.',
    status: 'in_progress',
    owner: ACTOR.codex,
    progress: {
      summary: 'Connection pool and grant reads pass against the test database.',
      next_step: 'Port the presence writes and run the broker integration suite.',
      at: at(38),
    },
    references: [],
    revision: 14,
    created_at: at(60 * 50),
    updated_at: at(38),
    history: [{ at: at(60 * 50), actor: ACTOR.codex, kind: 'created' }],
  },
  {
    kind: 'session',
    project: PROJECT.code,
    id: SESSION.vulkan,
    title: 'Rerank smoke tests on Vulkan',
    status: 'in_progress',
    owner: ACTOR.claude,
    progress: { summary: 'CPU smoke passes with a short pair.', next_step: 'Run the 8192-token pair in the Vulkan container.', at: at(130) },
    references: [],
    revision: 4,
    created_at: at(60 * 8),
    updated_at: at(130),
    history: [{ at: at(60 * 8), actor: ACTOR.claude, kind: 'created' }],
  },
  {
    kind: 'session',
    project: PROJECT.code,
    id: SESSION.s3,
    title: 'Drop the local S3 gateway',
    description: 'The broker serves storage directly; the local gateway and its config go away.',
    status: 'completed',
    owner: ACTOR.codex,
    progress: { summary: 'Gateway removed; docs and config examples updated.', at: at(60 * 30) },
    references: [],
    revision: 11,
    created_at: at(60 * 96),
    updated_at: at(60 * 30),
    history: [{ at: at(60 * 96), actor: ACTOR.codex, kind: 'created' }],
  },
  {
    kind: 'session',
    project: PROJECT.code,
    id: SESSION.json,
    title: 'Lossless JSON for 64-bit ids',
    status: 'completed',
    owner: ACTOR.claude,
    references: [],
    revision: 6,
    created_at: at(60 * 24 * 6),
    updated_at: at(60 * 24 * 5),
    history: [{ at: at(60 * 24 * 6), actor: ACTOR.claude, kind: 'created' }],
  },
  {
    kind: 'session',
    project: PROJECT.broker,
    id: '01JD9AB2C3D4E5F6G7H8J9K0LM',
    title: 'Admin console grant presets',
    status: 'in_progress',
    owner: ACTOR.claude,
    progress: { summary: 'Presets now include module and presence rights.', next_step: 'Show who loses access before a grant is removed.', at: at(22) },
    references: [],
    revision: 3,
    created_at: at(60 * 5),
    updated_at: at(22),
    history: [{ at: at(60 * 5), actor: ACTOR.claude, kind: 'created' }],
  },
]

const ui = SESSION.ui
const code = PROJECT.code
const tokens = task(ui, code, 'Design tokens and both themes', {
  status: 'completed',
  minutes: 60 * 20,
  description: 'Colour, radius, spacing, shadow and type tokens as CSS variables, light and dark, AA contrast.',
  acceptance: ['Light and dark themes follow the OS', 'No flash of the wrong theme', 'Contrast test passes'],
})
const shell = task(ui, code, 'App shell: nav rail, top bar, bottom tabs', { status: 'completed', minutes: 60 * 12 })
const palette = task(ui, code, 'Command palette (Ctrl/Cmd+K)', { status: 'completed', minutes: 60 * 9 })
const nowPage = task(ui, code, 'Now page on the snapshot endpoint', {
  status: 'completed',
  minutes: 60 * 3,
  progress: { summary: 'Sections render with loading, empty and error states.', at: at(60 * 3) },
})
const codePage = task(ui, code, 'Code screen: search, source, callers and impact', {
  status: 'in_progress',
  owner: ACTOR.claude,
  priority: 1,
  minutes: 4,
  description:
    'One search box with sensible defaults. Opening a symbol shows its source with line numbers, plus callers, callees and impact side by side.',
  acceptance: [
    'Search defaults to hybrid and falls back to text matches without a model',
    'Mode, metric and rerank live under Advanced',
    'Source, callers, callees and impact fit on one screen at 1440 px',
    'Cypher sits behind an "Advanced query" toggle',
  ],
  progress: {
    summary: 'Search and the results list work; symbol source renders with line numbers.',
    next_step: 'Add callers, callees and impact next to the source.',
    at: at(4),
  },
  comments: [
    {
      id: '01JEC0MMENT0000000000000A1',
      kind: 'decision',
      body: 'Impact is computed with a two-hop CALLS query, as the old explorer did. A dedicated endpoint can come later.',
      actor: ACTOR.claude,
      at: at(50),
    },
  ],
  history: [
    { at: at(60 * 4), actor: ACTOR.claude, kind: 'created' },
    { at: at(60 * 2), actor: ACTOR.claude, kind: 'updated', fields_changed: ['status', 'owner', 'progress'] },
    { at: at(50), actor: ACTOR.claude, kind: 'comment' },
    { at: at(4), actor: ACTOR.claude, kind: 'updated', fields_changed: ['progress'] },
  ],
})
const workPage = task(ui, code, 'Work: list, session detail and task actions', {
  minutes: 60 * 4,
  depends_on: [codePage.id],
  ready: false,
  description: 'Merge sessions and tasks into one Work area. Let people change status, flag a task and leave a note for the agent.',
})
const i18n = task(ui, code, 'English and Brazilian Portuguese text', {
  status: 'in_progress',
  owner: ACTOR.codex,
  minutes: 75,
  task_type: 'content',
  flagged: true,
  progress: { summary: 'Shell and Now are translated.', next_step: 'Translate Code and Work.', at: at(75) },
  comments: [
    {
      id: '01JEC0MMENT0000000000000A2',
      kind: 'problem',
      body: 'Some terms have no settled Portuguese yet ("rerank", "embedding"). Need a glossary decision before translating Code.',
      actor: ACTOR.codex,
      at: at(80),
    },
  ],
})
const a11y = task(ui, code, 'Keyboard and screen reader pass', { minutes: 60 * 4, task_type: 'review', priority: 3 })
const wire = task(ui, code, 'Wire the real endpoints', {
  minutes: 60 * 4,
  depends_on: [codePage.id, workPage.id],
  ready: false,
  schedule: { due_date: '2026-12-12' },
})

const mysql = SESSION.mysql
const mysqlTasks = [
  task(mysql, code, 'Connection pool with rollback on drop', { status: 'completed', minutes: 60 * 30, owner: ACTOR.codex }),
  task(mysql, code, 'Grant reads from MySQL', { status: 'completed', minutes: 60 * 20, owner: ACTOR.codex }),
  task(mysql, code, 'Presence writes', {
    status: 'in_progress',
    minutes: 38,
    owner: ACTOR.codex,
    progress: { summary: 'Schema migrated.', next_step: 'Write instances and heartbeats.', at: at(38) },
  }),
  task(mysql, code, 'Broker integration suite against MySQL', {
    minutes: 60 * 3,
    flagged: true,
    comments: [
      {
        id: '01JEC0MMENT0000000000000A3',
        kind: 'problem',
        body: 'The suite needs a MySQL 8.4 container; CI only has 8.0. Waiting for a decision on the CI image.',
        actor: ACTOR.codex,
        at: at(60 * 3),
      },
    ],
  }),
]

const vulkan = SESSION.vulkan
const vulkanTasks = [
  task(vulkan, code, 'CPU smoke with a short pair', { status: 'completed', minutes: 60 * 6, owner: ACTOR.claude }),
  task(vulkan, code, 'Vulkan container with the release toolchain', {
    status: 'in_progress',
    minutes: 130,
    owner: ACTOR.claude,
    progress: { summary: 'Image builds.', next_step: 'Run the 8192-token pair.', at: at(130) },
  }),
  task(vulkan, code, 'Budget the real-GGUF fixture copy', { minutes: 60 * 7 }),
  task(vulkan, code, 'Document the Vulkan test entry point', { minutes: 60 * 7, task_type: 'docs', priority: 3 }),
]

const doneS3 = [1, 2, 3, 4, 5].map((n) =>
  task(SESSION.s3, code, ['Remove the gateway crate', 'Delete gateway config keys', 'Update config.example.yaml', 'Fix docs links', 'Release notes'][n - 1], {
    status: 'completed',
    minutes: 60 * 30 + n * 20,
    owner: ACTOR.codex,
  }),
)
const doneJson = ['Parse u64 with lossless-json', 'Show ids as strings', 'Tests for 2^53+ ids'].map((title, n) =>
  task(SESSION.json, code, title, { status: 'completed', minutes: 60 * 24 * 5 + n * 30, owner: ACTOR.claude }),
)

const brokerTasks = [
  task('01JD9AB2C3D4E5F6G7H8J9K0LM', PROJECT.broker, 'Presets bundle module and presence rights', {
    status: 'in_progress',
    minutes: 22,
    owner: ACTOR.claude,
  }),
  task('01JD9AB2C3D4E5F6G7H8J9K0LM', PROJECT.broker, 'Impact preview when removing a grant', { minutes: 60 }),
]

export const tasks: Task[] = [
  tokens,
  shell,
  palette,
  nowPage,
  codePage,
  workPage,
  i18n,
  a11y,
  wire,
  ...mysqlTasks,
  ...vulkanTasks,
  ...doneS3,
  ...doneJson,
  ...brokerTasks,
]
