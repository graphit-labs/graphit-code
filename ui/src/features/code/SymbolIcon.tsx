import { Box, Braces, CircleDot, SquareFunction, Variable } from 'lucide-react'

const ICONS: Record<string, typeof Box> = {
  Function: SquareFunction,
  Method: SquareFunction,
  Struct: Box,
  Class: Box,
  Enum: Braces,
  Trait: Braces,
  Interface: Braces,
  Variable: Variable,
  Constant: Variable,
}

export function SymbolIcon({ kind, className }: { kind: string; className?: string }) {
  const Icon = ICONS[kind] ?? CircleDot
  return <Icon aria-hidden className={className} />
}
