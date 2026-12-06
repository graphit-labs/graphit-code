---
title: "AST profile fields"
description: "YAML fields of AST language profiles: queries, selectors, contexts, targets, exports, complexity and embedded languages."
---

# AST profile fields

A language profile is a YAML file that tells the built-in Tree-sitter or ANTLR parser which syntax
becomes graph entities and relationships. Where profiles live and how to test them is in
[Languages and parsers](../guides/languages-and-parsers.md). The shipped profiles are good
examples; start from the one for your language.

## Shape

```yaml
language: example
extensions: [".exm"]
parser: tree-sitter            # or antlr4
grammar: tree-sitter-example
merge: false
exclusive: false

exports:
  strategy: modifier
  config: { keyword: public }

self_keywords: ["this."]
context_types:
  class_declaration: Class
  function_declaration: Function
context_name_queries:
  class_declaration: '(class_declaration name: (_) @name) @context'
anon_func_types: [arrow_function, function_expression]
declaration_types: [class_declaration, function_declaration]
comment_types: [comment]
embed_labels: [Class, Function, Comment]

target_rules:
  CALLS: { labels: [Function, Method], fallback: stub }

complexity:
  node_types: [if_statement, for_statement, case_clause]
  operators: ["&&", "||"]

queries:
  - data_key: functions
    graph_label: Function
    pattern: '(function_declaration name: (identifier) @name) @scope'
    span_capture: scope
  - data_key: calls
    type: relation
    relation_type: CALLS
    pattern: '(call_expression function: (identifier) @name)'
```

Unknown fields make the file invalid; invalid files are reported and skipped.

## Top-level fields

| Field | Meaning |
|---|---|
| `language` | Language identity (case-insensitive). Files at different levels are matched by this value, not by file name. Required. |
| `extensions` | Extensions claimed by the profile, e.g. `[".go"]`. |
| `parser` | `tree-sitter` (default) or `antlr4`. |
| `grammar` | Built-in grammar name; defaults to `tree-sitter-<language>` or `antlr-<language>`. |
| `start_rule` | Descriptive ANTLR entry rule. |
| `merge` | `true` applies the file on top of the lower-level profile; otherwise it replaces it. |
| `exclusive` | `true` keeps the grammar selectable by name (`ast.grammar`) but does not claim its extensions. |
| `queries` | Extraction rules (below). |
| `exports` | Visibility rule (below). |
| `self_keywords` | Receiver prefixes such as `this.` or `self.` used to resolve calls. |
| `context_types` | Syntax node kind → graph label for nodes that own nested entities. |
| `context_requires_entity` | Context kinds that must also match an entity query. |
| `context_name_queries` | Tree-sitter queries binding `@context` and `@name` for context nodes. |
| `antlr_contexts` | ANTLR XPath owner definitions (`pattern`, `label`, `name`). |
| `anon_func_types` | Node kinds treated as anonymous functions assigned to names. |
| `declaration_types` | Declaration kinds whose preceding comment is the docstring. |
| `comment_types` | Node kinds treated as comments. |
| `embed_labels` | Labels that receive semantic vectors, in priority order. Empty means none. All entities are still lexically searchable. A labelled entity embeds its own text; members (fields, variables, columns, enum members and similar), single-line nested entities, nested entities that start before their container's name (the enum of `typedef enum {…} T;`) and data leaves stay in their container's text and get no vector of their own. |
| `target_rules` | Per relationship type: allowed target labels and fallback. |
| `complexity` | Decision points for complexity metrics. |
| `text_normalizers` | Named text-decoding rules for embedded blocks. |
| `embedded` | Selectors for regions written in another language. |

## Query fields

Each query emits entities, or relationships when `type: relation`. Queries with the same
`data_key` form a group; under `merge: true`, redeclaring a key replaces the whole group.

| Field | Meaning |
|---|---|
| `data_key` | Group name. Required. |
| `graph_label` | Label of the emitted entity. |
| `pattern` | Tree-sitter query or ANTLR XPath, depending on `parser`. Required. |
| `name_capture` | Tree-sitter capture for the name (default `name`, written without `@`). |
| `type` | `entity` (default) or `relation`. |
| `relation_type` | Relationship name, e.g. `CALLS`. |
| `value_capture`, `value_label` | Capture a value as its own searchable node (both required together). |
| `captures` | ANTLR capture slots `name`, `value`, `span`, `parent`, `qualifier`, each a list of `xpath`, `nearest_descendant` or `nearest_ancestor` steps. |
| `select`, `keyword`, `child_rule`, `negate` | ANTLR filters on the matched node. |
| `name_reject` | Regular expression; matching names are dropped. |
| `span_capture` | Capture covering the whole entity (name and body). |
| `context_capture` | Capture of the scope owned by the entity. |
| `declaration_capture` | Capture of the declaration used for exports and complexity. |
| `name_is_data` | Treat the name as a data value (outer quotes removed). |
| `parent_capture`, `parent_label` | Explicit parent name and its label (both required together). |
| `target_labels` | Labels a relationship may resolve to (merged with `target_rules`). |
| `qualifier_capture` | Qualifies the target as `QUALIFIER.NAME`. |
| `target_fallback` | For unresolved targets: `stub` (default), `file`, or a label for a placeholder. |

### Relationship types

`CALLS` and `INSTANTIATES` become call sites. `DECORATOR` and `EXPORT` have dedicated handling.
`SELECTS`, `INSERTS`, `UPDATES`, `DELETES`, `ALTERS`, `DROPS`, `TRUNCATES` and `REFERENCES` are
database edges. Any other name becomes a generic reference. Names ending in `_FIELD` need an owning
context.

## Tree-sitter selectors

Use the grammar's [query language](https://tree-sitter.github.io/tree-sitter/using-parsers/queries/3-predicates-and-directives.html).
Keep predicates inside the same parenthesized pattern:

```yaml
pattern: '((comment) @name (#match? @name "go:build"))'
```

`(node) @body (#eq? @body "x")` is two patterns; write `((node) @body (#eq? @body "x"))`.

## ANTLR selectors

`pattern` is ANTLR XPath (`/rule`, `//rule`). Captures are ordered steps:

```yaml
pattern: '//general_element_part'
child_rule: function_argument
captures:
  name: [{xpath: '/id_expression'}]
  qualifier: [{nearest_ancestor: update_statement}, {xpath: '/general_table_ref'}]
```

Contexts use `antlr_contexts`:

```yaml
antlr_contexts:
  - pattern: '//create_procedure_body'
    label: Procedure
    name: [{xpath: '/procedure_name'}]
```

## Target resolution

```yaml
target_rules:
  CALLS:   { labels: [Function, Method], fallback: stub }
  SELECTS: { labels: [Table, View], fallback: Table }
```

`labels` empty means every label the profile emits. A relationship is linked only when exactly one
target matches; otherwise the fallback applies.

## Exports

| Strategy | Options | Exported when |
|---|---|---|
| `capitalized_name` | — | the name starts with `A`–`Z` |
| `no_prefix` | `config.prefix` (default `_`) | the name lacks the prefix |
| `modifier` | `config.keyword` | the declaration contains the keyword |
| `export_statement` | — | the name is under an `export_statement` |
| `no_modifier` | `config_list.keywords` | the declaration contains none of the keywords |
| `no_static` | — | the declaration is not `static` |
| `none` | — | never (also used for unknown strategies) |

## Complexity

| Field | Meaning |
|---|---|
| `node_types` | Named node kinds counted as decisions. |
| `operators` | Leaf tokens counted as decisions, e.g. `&&`. |
| `head_calls` | For grammars where control forms are generic calls: `node_type`, `names`, `pair_names` (e.g. `cond`), `subject_pair_names` (e.g. `case`). |

Nested declarations are scored separately.

## Embedded languages

`embedded` is an ordered list; the first matching block owns a region.

| Field | Meaning |
|---|---|
| `pattern` | Host-language query selecting the body (and optionally a language value). Required. |
| `text_capture` | Capture whose text is parsed. Required. |
| `lang_capture` | Capture holding a language selector, e.g. `ts`. |
| `default` | Language when no selector is present. |
| `languages` | Map of selector values to language names; unknown values are skipped. |
| `host_labels` | Labels of the host entity that owns the embedded code. |
| `wrap_prefix`, `wrap_suffix` | Same-line text added around the fragment before parsing. |
| `normalize` | Name of a `text_normalizers` entry. |

Embedded entities keep their own language and the host file's line numbers.

### Text normalizers

```yaml
text_normalizers:
  entities:
    replace: { "&lt;": "<", "&gt;": ">", "&amp;": "&" }
    numeric_char_refs: true
```

Replacements cannot contain newlines, so line numbers are preserved.

## Merging rules (`merge: true`)

- Scalars and lists are inherited when omitted and replaced when set (an empty list counts as
  omitted).
- `queries` merge by `data_key`.
- `context_types`, `context_name_queries`, `target_rules` and `text_normalizers` merge by key.
- `embedded` blocks are prepended to the lower ones.
- `complexity` sub-fields are inherited independently.
- `exclusive: true` is inherited and cannot be reset to `false`; `merge` is not inherited.
