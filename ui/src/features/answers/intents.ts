import { Expand, Lightbulb, MessageCircleQuestionMark, PenLine } from 'lucide-react'

/** The icon of each thing a person may ask of an Answer. */
export const INTENT_ICON = { correct: PenLine, clarify: Lightbulb, expand: Expand, ask: MessageCircleQuestionMark } as const
