use super::{OwnTextEntity, own_text_projections};

/// The entity whose extent is the first occurrence of `text` in `source`.
fn at<'a>(source: &str, text: &str, kind: &'a str, language: &'a str) -> OwnTextEntity<'a> {
    let start = source.find(text).expect("fixture text present");
    OwnTextEntity {
        name_end: 0,
        start,
        end: start + text.len(),
        kind,
        language,
    }
}

/// How many projections hold `line` (trimmed) as one of their lines.
fn holders(projections: &[Option<String>], line: &str) -> usize {
    projections
        .iter()
        .flatten()
        .filter(|text| text.lines().any(|candidate| candidate.trim() == line))
        .count()
}

const RUST: &str = "//! Crate docs.

/// A point in space.
#[derive(Debug)]
pub struct Point {
    /// X coordinate.
    pub x: f64,
    pub y: f64,
}

impl Point {
    /// Distance to the origin.
    ///
    /// Uses the Euclidean norm.
    pub fn norm(&self) -> f64 {
        // square root of sum of squares
        (self.x * self.x + self.y * self.y).sqrt()
    }
}
";

#[test]
fn rust_docs_stay_with_their_entity_and_members_stay_inline() {
    let point = "pub struct Point {\n    /// X coordinate.\n    pub x: f64,\n    pub y: f64,\n}";
    let norm = "pub fn norm(&self) -> f64 {\n        // square root of sum of squares\n        (self.x * self.x + self.y * self.y).sqrt()\n    }";
    let entities = [
        at(RUST, point, "Struct", "rust"),
        at(RUST, "pub x: f64", "Field", "rust"),
        at(RUST, "pub y: f64", "Field", "rust"),
        at(RUST, norm, "Function", "rust"),
    ];
    let planned = own_text_projections(RUST, &entities);
    assert_eq!(
        planned[0].as_deref(),
        Some(&format!("/// A point in space.\n#[derive(Debug)]\n{point}")[..])
    );
    assert_eq!(planned[1], None, "a member stays inline in its container");
    assert_eq!(planned[2], None);
    let method = planned[3].as_deref().unwrap();
    assert!(method.starts_with(
        "    /// Distance to the origin.\n    ///\n    /// Uses the Euclidean norm.\n"
    ));
    assert!(method.ends_with(norm));
    // Every doc and body comment is in exactly one vector.
    for line in [
        "/// A point in space.",
        "/// X coordinate.",
        "/// Uses the Euclidean norm.",
        "// square root of sum of squares",
    ] {
        assert_eq!(holders(&planned, line), 1, "{line}");
    }
}

const TYPESCRIPT: &str = "export class Account {
  private balance = 0;

  /**
   * Deposit money into the account.
   * Rejects negative amounts.
   */
  deposit(amount: number): void {
    // guard against refunds
    if (amount < 0) throw new Error(\"negative\");
    this.balance += amount;
  }

  /** Current balance. */
  get total(): number {
    return this.balance;
  }
}
";

#[test]
fn class_keeps_method_signatures_and_doc_summaries_while_methods_keep_bodies() {
    let deposit_start = TYPESCRIPT.find("deposit(amount").unwrap();
    let deposit_end = TYPESCRIPT[deposit_start..].find("\n  }").unwrap() + deposit_start + 4;
    let total_start = TYPESCRIPT.find("get total").unwrap();
    let total_end = TYPESCRIPT[total_start..].find("\n  }").unwrap() + total_start + 4;
    let entities = [
        OwnTextEntity {
            name_end: 0,
            start: TYPESCRIPT.find("export class").unwrap() + 7,
            end: TYPESCRIPT.trim_end().len(),
            kind: "Class",
            language: "typescript",
        },
        at(TYPESCRIPT, "balance = 0", "Field", "typescript"),
        OwnTextEntity {
            name_end: 0,
            start: deposit_start,
            end: deposit_end,
            kind: "Method",
            language: "typescript",
        },
        OwnTextEntity {
            name_end: 0,
            start: total_start,
            end: total_end,
            kind: "Method",
            language: "typescript",
        },
    ];
    let planned = own_text_projections(TYPESCRIPT, &entities);
    let class = planned[0].as_deref().unwrap();
    assert_eq!(
        class,
        "class Account {\n  private balance = 0;\n\n   * Deposit money into the account.\n  deposit(amount: number): void { …\n\n  /** Current balance. */\n  get total(): number { …\n}"
    );
    let deposit = planned[2].as_deref().unwrap();
    assert!(deposit.starts_with("  /**\n   * Deposit money into the account.\n   * Rejects negative amounts.\n   */\n  deposit("));
    assert!(deposit.contains("this.balance += amount;"));
    assert!(
        planned[3]
            .as_deref()
            .unwrap()
            .starts_with("  /** Current balance. */\n  get total()")
    );
    // Full doc and body text appear in one vector; only the summary repeats.
    for line in [
        "* Rejects negative amounts.",
        "// guard against refunds",
        "this.balance += amount;",
        "return this.balance;",
    ] {
        assert_eq!(holders(&planned, line), 1, "{line}");
    }
    assert_eq!(holders(&planned, "* Deposit money into the account."), 2);
}

const PYTHON: &str = "class Cache:
    \"\"\"Bounded LRU cache.\"\"\"

    def get(self, key):
        \"\"\"Return the cached value.

        Moves the key to the front.
        \"\"\"
        # touch the entry
        return self.items.pop(key)
";

#[test]
fn python_docstrings_summarize_methods_in_their_class() {
    let method = &PYTHON[PYTHON.find("def get").unwrap()..PYTHON.trim_end().len()];
    let entities = [
        OwnTextEntity {
            name_end: 0,
            start: 0,
            end: PYTHON.trim_end().len(),
            kind: "Class",
            language: "python",
        },
        at(PYTHON, method, "Function", "python"),
    ];
    let planned = own_text_projections(PYTHON, &entities);
    assert_eq!(
        planned[0].as_deref(),
        Some(
            "class Cache:\n    \"\"\"Bounded LRU cache.\"\"\"\n\n    def get(self, key):\n        \"\"\"Return the cached value. …"
        )
    );
    assert_eq!(planned[1].as_deref(), Some(method));
    assert_eq!(holders(&planned, "Moves the key to the front."), 1);
    assert_eq!(holders(&planned, "# touch the entry"), 1);
}

const JSON: &str = "{
  \"server\": {
    \"listen\": {
      \"host\": \"0.0.0.0\",
      \"port\": 8080
    },
    \"name\": \"api\"
  },
  \"version\": 2,
  \"debug\": false
}
";

#[test]
fn json_containers_hold_their_leaves_and_nested_containers_are_stubbed() {
    let server = &JSON[JSON.find("\"server\"").unwrap()..JSON.find("\n  },").unwrap() + 4];
    let listen = &JSON[JSON.find("\"listen\"").unwrap()..JSON.find("\n    },").unwrap() + 6];
    let entities = [
        at(JSON, server, "Pair", "json"),
        at(JSON, listen, "Pair", "json"),
        at(JSON, "\"host\": \"0.0.0.0\"", "Pair", "json"),
        at(JSON, "\"port\": 8080", "Pair", "json"),
        at(JSON, "\"name\": \"api\"", "Pair", "json"),
        at(JSON, "\"version\": 2", "Pair", "json"),
        at(JSON, "\"debug\": false", "Pair", "json"),
    ];
    let planned = own_text_projections(JSON, &entities);
    assert_eq!(
        planned[0].as_deref(),
        Some("\"server\": {\n    \"listen\": { …,\n    \"name\": \"api\"\n  }")
    );
    assert_eq!(planned[1].as_deref(), Some(listen));
    assert!(
        planned[2..5].iter().all(Option::is_none),
        "leaves stay inline"
    );
    // Uncovered top-level leaves form one run carried by its first entity.
    assert_eq!(
        planned[5].as_deref(),
        Some("\"version\": 2,\n  \"debug\": false")
    );
    assert_eq!(planned[6], None);
    for line in ["\"host\": \"0.0.0.0\",", "\"name\": \"api\""] {
        assert_eq!(holders(&planned, line), 1, "{line}");
    }
}

const XML: &str = "<!-- Build settings. -->
<project>
  <!-- compiler flags -->
  <build>
    <flag>-O2</flag>
    <flag>-g</flag>
  </build>
  <name>demo</name>
</project>
";

#[test]
fn xml_elements_nest_without_repeating_their_subtrees() {
    let project = &XML[XML.find("<project>").unwrap()..XML.trim_end().len()];
    let build = &XML[XML.find("<build>").unwrap()..XML.find("</build>").unwrap() + 8];
    let entities = [
        at(XML, "<!-- Build settings. -->", "Comment", "xml"),
        at(XML, project, "Element", "xml"),
        at(XML, "<!-- compiler flags -->", "Comment", "xml"),
        at(XML, build, "Element", "xml"),
        at(XML, "<flag>-O2</flag>", "Element", "xml"),
        at(XML, "-O2", "Text", "xml"),
        at(XML, "<flag>-g</flag>", "Element", "xml"),
        at(XML, "<name>demo</name>", "Element", "xml"),
    ];
    let planned = own_text_projections(XML, &entities);
    assert_eq!(
        planned[1].as_deref(),
        Some(
            "<!-- Build settings. -->\n<project>\n  <!-- compiler flags -->\n  <build> …\n  <name>demo</name>\n</project>"
        )
    );
    assert_eq!(
        planned[3].as_deref(),
        Some(
            "  <!-- compiler flags -->\n  <build>\n    <flag>-O2</flag>\n    <flag>-g</flag>\n  </build>"
        )
    );
    assert_eq!(
        planned[0], None,
        "an attached comment belongs to its element"
    );
    assert_eq!(planned[2], None);
    assert!(planned[4..].iter().all(Option::is_none));
    assert_eq!(holders(&planned, "<flag>-O2</flag>"), 1);
    // The summary of the child's doc travels with its first line in the parent.
    assert_eq!(holders(&planned, "<!-- compiler flags -->"), 2);
}

const GO: &str = "// Package geometry measures shapes.
// It has no dependencies.
package geometry

import \"math\"

// Area of a circle.
func Area(r float64) float64 {
\t// pi r squared
\treturn math.Pi * r * r
}
";

#[test]
fn top_level_comment_runs_keep_one_vector_and_attached_comments_join_their_entity() {
    let area = &GO[GO.find("func Area").unwrap()..GO.trim_end().len()];
    let entities = [
        at(GO, "// Package geometry measures shapes.", "Comment", "go"),
        at(GO, "// It has no dependencies.", "Comment", "go"),
        at(GO, "// Area of a circle.", "Comment", "go"),
        at(GO, area, "Function", "go"),
        at(GO, "// pi r squared", "Comment", "go"),
    ];
    let planned = own_text_projections(GO, &entities);
    assert_eq!(
        planned[0].as_deref(),
        Some("// Package geometry measures shapes.\n// It has no dependencies.")
    );
    assert_eq!(planned[1], None);
    assert_eq!(planned[2], None);
    assert_eq!(
        planned[3].as_deref(),
        Some(&format!("// Area of a circle.\n{area}")[..])
    );
    assert_eq!(planned[4], None, "a body comment stays in its function");
    for line in [
        "// It has no dependencies.",
        "// Area of a circle.",
        "// pi r squared",
    ] {
        assert_eq!(holders(&planned, line), 1, "{line}");
    }
}

#[test]
fn projections_depend_only_on_entity_text_not_on_position() {
    let shifted = format!("// unrelated header\nconst A: u8 = 1;\n\n{RUST}");
    let point = "pub struct Point {\n    /// X coordinate.\n    pub x: f64,\n    pub y: f64,\n}";
    let plan = |source: &str| {
        own_text_projections(
            source,
            &[
                at(source, point, "Struct", "rust"),
                at(source, "pub x: f64", "Field", "rust"),
            ],
        )
    };
    assert_eq!(plan(RUST), plan(&shifted));
    assert_eq!(plan(RUST), plan(RUST));
}

#[test]
fn identical_extents_share_one_input_and_single_line_nested_entities_stay_inline() {
    let source = "trait Shape {\n    fn area(&self) -> f64;\n    fn name(&self) -> &str {\n        \"shape\"\n    }\n}\n";
    let whole = source.trim_end();
    let name = &source[source.find("fn name").unwrap()..source.find("    }\n}").unwrap() + 5];
    let entities = [
        at(source, whole, "Trait", "rust"),
        at(source, whole, "Type", "rust"),
        at(source, "fn area(&self) -> f64;", "Function", "rust"),
        at(source, name, "Function", "rust"),
    ];
    let planned = own_text_projections(source, &entities);
    assert_eq!(
        planned[0].as_deref(),
        Some("trait Shape {\n    fn area(&self) -> f64;\n    fn name(&self) -> &str { …\n}")
    );
    assert_eq!(
        planned[1], planned[0],
        "a duplicate extent shares one input"
    );
    assert_eq!(planned[2], None, "a single-line nested entity stays inline");
    assert_eq!(planned[3].as_deref(), Some(name));
}

#[test]
fn a_child_before_the_parent_name_stays_inline() {
    let source = "typedef enum Kind {\n  A,\n  B,\n} Kind;\n";
    let typedef_end = source.trim_end().len();
    let entities = [
        OwnTextEntity {
            start: 0,
            end: typedef_end,
            name_end: typedef_end - 1,
            kind: "Type",
            language: "c",
        },
        OwnTextEntity {
            start: source.find("enum").unwrap(),
            end: source.find('}').unwrap() + 1,
            name_end: source.find(" {").unwrap(),
            kind: "Enum",
            language: "c",
        },
    ];
    let projections = own_text_projections(source, &entities);
    assert_eq!(projections[0].as_deref(), Some(source.trim_end()));
    assert_eq!(
        projections[1], None,
        "the enum is part of the typedef's text"
    );
}
