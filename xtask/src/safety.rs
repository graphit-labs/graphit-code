//! Keep native filesystem and process SDK exceptions within exact private functions.
use std::{fs, path::Path};
use syn::visit::{self, Visit};

pub(super) fn run(root: &Path) -> Result<(), String> {
    let source = root.join("crates/graphit-fs/src");
    let mut totals = (0, 0);
    let boundary = fs::read_to_string(source.join("lib.rs")).map_err(|e| e.to_string())?;
    let file = syn::parse_file(&boundary).map_err(|e| e.to_string())?;
    verify_crate_safety(&file)?;
    inspect_directory(&source, &source, SourceDomain::Filesystem, &mut totals)?;
    let core = root.join("crates/graphit-core/src");
    let core_boundary = fs::read_to_string(core.join("lib.rs")).map_err(|e| e.to_string())?;
    let core_file = syn::parse_file(&core_boundary).map_err(|e| e.to_string())?;
    verify_crate_safety(&core_file)?;
    inspect_directory(&core, &core, SourceDomain::Core, &mut totals)?;
    let process = root.join("crates/graphit-process/src");
    let process_boundary = fs::read_to_string(process.join("lib.rs")).map_err(|e| e.to_string())?;
    let process_file = syn::parse_file(&process_boundary).map_err(|e| e.to_string())?;
    verify_crate_safety(&process_file)?;
    inspect_directory(&process, &process, SourceDomain::Process, &mut totals)?;
    println!("Native safety boundary: scoped SDK functions and exact unsafe calls verified");
    Ok(())
}
fn verify_crate_safety(file: &syn::File) -> Result<(), String> {
    for (level, name) in [
        ("deny", "unsafe_code"),
        ("forbid", "unsafe_op_in_unsafe_fn"),
    ] {
        if !file.attrs.iter().any(|attribute| matches!(&attribute.meta, syn::Meta::List(list) if attribute.path().is_ident(level) && list.tokens.to_string() == name)) {
            return Err(format!("native safety boundary: missing crate {level}({name})"));
        }
    }
    Ok(())
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceDomain {
    Filesystem,
    Core,
    Process,
}
impl SourceDomain {
    fn namespace(self) -> &'static Path {
        match self {
            Self::Filesystem => Path::new(""),
            Self::Core => Path::new("graphit-core"),
            Self::Process => Path::new("graphit-process"),
        }
    }
}
fn inspect_directory(
    root: &Path,
    dir: &Path,
    domain: SourceDomain,
    totals: &mut (usize, usize),
) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            return Err("native safety boundary: symlink in source".into());
        }
        if kind.is_dir() {
            inspect_directory(root, &path, domain, totals)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;
            inspect_file(&domain.namespace().join(relative), &path, domain, totals)?;
        }
    }
    Ok(())
}
fn inspect_file(
    source: &Path,
    path: &Path,
    domain: SourceDomain,
    totals: &mut (usize, usize),
) -> Result<(), String> {
    if fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
    {
        return Err("native safety boundary: symlink in source".into());
    }
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let file = syn::parse_file(&text).map_err(|e| e.to_string())?;
    let mut audit = Audit {
        source: source.to_path_buf(),
        domain,
        function: None,
        block_base: 0,
        allowed: false,
        attribute_allowed: false,
        exception_scope: false,
        depth: 0,
        exceptions: 0,
        blocks: 0,
        errors: Vec::new(),
    };
    audit.visit_file(&file);
    if !audit.errors.is_empty() {
        return Err(format!(
            "native safety boundary {}: {}",
            path.display(),
            audit.errors.join(", ")
        ));
    }
    totals.0 += audit.exceptions;
    totals.1 += audit.blocks;
    Ok(())
}
struct Audit {
    source: std::path::PathBuf,
    domain: SourceDomain,
    function: Option<String>,
    block_base: usize,
    allowed: bool,
    attribute_allowed: bool,
    exception_scope: bool,
    depth: usize,
    exceptions: usize,
    blocks: usize,
    errors: Vec<String>,
}
fn process_async_signature(signature: &syn::Signature) -> bool {
    if !signature.generics.params.is_empty()
        || signature.inputs.len() != 1
        || signature.asyncness.is_some()
        || signature.constness.is_some()
        || signature.abi.is_some()
        || signature.variadic.is_some()
    {
        return false;
    }
    let Some(syn::FnArg::Typed(input)) = signature.inputs.first() else {
        return false;
    };
    if !matches!(input.pat.as_ref(), syn::Pat::Ident(pattern) if pattern.ident == "fd" && pattern.mutability.is_none() && pattern.by_ref.is_none() && pattern.subpat.is_none())
        || !matches!(input.ty.as_ref(), syn::Type::Path(path) if path.qself.is_none() && path.path.is_ident("NonblockingFd"))
    {
        return false;
    }
    let syn::ReturnType::Type(_, output) = &signature.output else {
        return false;
    };
    let syn::Type::Path(output) = output.as_ref() else {
        return false;
    };
    if output.qself.is_some() || output.path.leading_colon.is_some() {
        return false;
    }
    let mut segments = output.path.segments.iter();
    let (Some(io), Some(result), None) = (segments.next(), segments.next(), segments.next()) else {
        return false;
    };
    if io.ident != "io"
        || !matches!(io.arguments, syn::PathArguments::None)
        || result.ident != "Result"
    {
        return false;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &result.arguments else {
        return false;
    };
    if arguments.args.len() != 1 {
        return false;
    }
    let Some(syn::GenericArgument::Type(syn::Type::Path(async_fd))) = arguments.args.first() else {
        return false;
    };
    if async_fd.qself.is_some()
        || async_fd.path.leading_colon.is_some()
        || async_fd.path.segments.len() != 1
    {
        return false;
    }
    let Some(segment) = async_fd.path.segments.first() else {
        return false;
    };
    if segment.ident != "AsyncFd" {
        return false;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return false;
    };
    if arguments.args.len() != 1 {
        return false;
    }
    matches!(arguments.args.first(), Some(syn::GenericArgument::Type(syn::Type::Path(fd))) if fd.qself.is_none() && fd.path.is_ident("NonblockingFd"))
}

impl<'ast> Visit<'ast> for Audit {
    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        let before = self.allowed;
        let scope_before = self.exception_scope;
        let function_before = self.function.clone();
        let counts_before = (self.exceptions, self.blocks);
        let base_before = self.block_base;
        self.block_base = self.blocks;
        let name = function.sig.ident.to_string();
        let listed = (self.source == Path::new("windows.rs") && name == "set_junction")
            || (self.source == Path::new("exclusive_rename.rs")
                && name == "extend_windows_rename_path");
        let process_job = self.domain == SourceDomain::Process
            && self.source == Path::new("graphit-process/windows_job.rs")
            && name == "active_processes";
        let process_async = self.domain == SourceDomain::Process
            && self.source == Path::new("graphit-process/unix_async_fd.rs")
            && name == "register"
            && process_async_signature(&function.sig);
        let exact_visibility = matches!(function.vis, syn::Visibility::Inherited);
        self.allowed =
            ((self.domain == SourceDomain::Filesystem && listed) || process_job || process_async)
                && self.depth == 0
                && exact_visibility
                && function.sig.unsafety.is_none();
        self.function = self.allowed.then_some(name);
        self.exception_scope |= self.allowed;
        self.depth += 1;
        for attribute in &function.attrs {
            self.attribute_allowed = self.allowed;
            self.visit_attribute(attribute);
            self.attribute_allowed = false;
        }
        self.visit_signature(&function.sig);
        self.visit_block(&function.block);
        self.depth -= 1;
        if self.allowed
            && (
                self.exceptions - counts_before.0,
                self.blocks - counts_before.1,
            ) != (1, 1)
        {
            self.errors
                .push("native function requires exactly its listed exception/calls".into());
        }
        self.block_base = base_before;
        self.function = function_before;
        self.allowed = before;
        self.exception_scope = scope_before;
    }
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        self.depth += 1;
        visit::visit_item_mod(self, module);
        self.depth -= 1;
    }
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if self.source == Path::new("lib.rs") && !matches!(item.vis, syn::Visibility::Inherited) {
            let allowed = matches!(&item.tree, syn::UseTree::Path(path) if matches!(path.ident.to_string().as_str(), "exclusive_rename" | "private_file"));
            if !allowed {
                self.errors
                    .push("native public export outside qualified facade modules".into());
            }
        }
        visit::visit_item_use(self, item);
    }
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        if let syn::Meta::List(list) = &attribute.meta
            && contains_identifier(list.tokens.clone(), "unsafe_code")
            && !attribute.path().is_ident("deny")
            && !attribute.path().is_ident("forbid")
        {
            if self.attribute_allowed
                && attribute.path().is_ident("allow")
                && list.tokens.to_string() == "unsafe_code"
            {
                self.exceptions += 1;
            } else {
                self.errors
                    .push("unsafe exception outside listed private SDK function".into());
            }
        }
        visit::visit_attribute(self, attribute);
    }
    fn visit_expr_unsafe(&mut self, block: &'ast syn::ExprUnsafe) {
        if self.allowed {
            self.blocks += 1;
            let bounded_call = matches!(block.block.stmts.as_slice(), [syn::Stmt::Expr(syn::Expr::Call(call), None)] if expected_arguments(&self.source, self.function.as_deref().unwrap_or(""), self.blocks - self.block_base, call));
            if !bounded_call {
                self.errors.push(
                    "unsafe block must contain only its listed SDK call and arguments".into(),
                );
            }
        } else {
            self.errors
                .push("unsafe block outside listed private SDK function".into());
        }
        visit::visit_expr_unsafe(self, block);
    }
    fn visit_signature(&mut self, signature: &'ast syn::Signature) {
        if signature.unsafety.is_some() {
            self.errors.push("unsafe function is not permitted".into());
        }
        visit::visit_signature(self, signature);
    }
    fn visit_macro(&mut self, invocation: &'ast syn::Macro) {
        if self.exception_scope || invocation.path.is_ident("include") {
            self.errors.push(
                "macros are not permitted in the native exception or as source includes".into(),
            );
        }
        if contains_identifier(invocation.tokens.clone(), "unsafe")
            || contains_identifier(invocation.tokens.clone(), "unsafe_code")
        {
            self.errors
                .push("unsafe tokens in macros are not permitted".into());
        }
        visit::visit_macro(self, invocation);
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if item.unsafety.is_some() {
            self.errors.push("unsafe impl is not permitted".into());
        }
        visit::visit_item_impl(self, item);
    }
    fn visit_impl_item_fn(&mut self, method: &'ast syn::ImplItemFn) {
        let before = self.allowed;
        self.allowed = false;
        self.depth += 1;
        if self.exception_scope {
            self.errors
                .push("methods nested in a native exception are not permitted".into());
        }
        visit::visit_impl_item_fn(self, method);
        self.depth -= 1;
        self.allowed = before;
    }
    fn visit_trait_item_fn(&mut self, method: &'ast syn::TraitItemFn) {
        let before = self.allowed;
        self.allowed = false;
        self.depth += 1;
        if self.exception_scope {
            self.errors
                .push("methods nested in a native exception are not permitted".into());
        }
        visit::visit_trait_item_fn(self, method);
        self.depth -= 1;
        self.allowed = before;
    }
    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        if item.unsafety.is_some() {
            self.errors.push("unsafe trait is not permitted".into());
        }
        visit::visit_item_trait(self, item);
    }
    fn visit_item_foreign_mod(&mut self, item: &'ast syn::ItemForeignMod) {
        self.errors
            .push("manual foreign blocks are not permitted outside the pinned SDK".into());
        visit::visit_item_foreign_mod(self, item);
    }
}
fn expected_arguments(source: &Path, function: &str, ordinal: usize, call: &syn::ExprCall) -> bool {
    let (name, expected): (&str, &[&str]) = match (source.to_str(), function, ordinal) {
        (Some("exclusive_rename.rs"), "extend_windows_rename_path", 1) => (
            "PathCchCanonicalizeEx",
            &[
                "output.as_mut_ptr()",
                "output.len()",
                "input.as_ptr()",
                "PATHCCH_ENSURE_IS_EXTENDED_LENGTH_PATH",
            ],
        ),
        (_, "register", 1) if source == Path::new("graphit-process/unix_async_fd.rs") => {
            ("AsyncFd::register", &["fd"])
        }
        (_, "active_processes", 1) if source == Path::new("graphit-process/windows_job.rs") => (
            "QueryInformationJobObject",
            &[
                "job.handle() as _",
                "JobObjectBasicAccountingInformation",
                "(&mut information as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast()",
                "std::mem::size_of_val(&information) as u32",
                "std::ptr::null_mut()",
            ],
        ),
        (Some("windows.rs"), "set_junction", 1) => (
            "DeviceIoControl",
            &[
                "file.as_raw_handle()",
                "FSCTL_SET_REPARSE_POINT",
                "buffer.as_ptr().cast()",
                "buffer.len() as u32",
                "std::ptr::null_mut()",
                "0",
                "&mut returned",
                "std::ptr::null_mut()",
            ],
        ),
        _ => return false,
    };
    syn::parse_str::<syn::Expr>(name).is_ok_and(|expression| *call.func == expression)
        && call.args.len() == expected.len()
        && call
            .args
            .iter()
            .zip(expected.iter())
            .all(|(actual, expected)| {
                syn::parse_str::<syn::Expr>(expected).is_ok_and(|expression| *actual == expression)
            })
}
fn contains_identifier(stream: proc_macro2::TokenStream, name: &str) -> bool {
    stream.into_iter().any(|token| match token {
        proc_macro2::TokenTree::Ident(id) => id == name,
        proc_macro2::TokenTree::Group(group) => contains_identifier(group.stream(), name),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn audit(code: &str) -> Audit {
        audit_in("windows.rs", code)
    }
    fn audit_in(source: &str, code: &str) -> Audit {
        let mut audit = Audit {
            source: source.into(),
            domain: if Path::new(source).starts_with("graphit-core") {
                SourceDomain::Core
            } else if Path::new(source).starts_with("graphit-process") {
                SourceDomain::Process
            } else {
                SourceDomain::Filesystem
            },
            function: None,
            block_base: 0,
            allowed: false,
            attribute_allowed: false,
            exception_scope: false,
            depth: 0,
            exceptions: 0,
            blocks: 0,
            errors: Vec::new(),
        };
        audit.visit_file(&syn::parse_file(code).unwrap());
        audit
    }

    #[test]
    fn process_job_allows_only_exact_private_accounting_query() {
        let source = include_str!("../../crates/graphit-process/src/windows_job.rs");
        let source_path = Path::new("graphit-process").join("windows_job.rs");
        let source_path = source_path.to_str().unwrap();
        let valid = audit_in(source_path, source);
        assert!(valid.errors.is_empty(), "{:?}", valid.errors);
        assert_eq!((valid.exceptions, valid.blocks), (1, 1));
        for invalid in [
            source.replace("fn active_processes", "pub fn active_processes"),
            source.replace("job.handle() as _", "other.handle() as _"),
            source.replace(
                "JobObjectBasicAccountingInformation,",
                "JobObjectBasicProcessIdList,",
            ),
            source.replace("std::mem::size_of_val(&information) as u32,", "0,"),
            source.replace("unsafe {", "unsafe { other();"),
        ] {
            assert!(!audit_in(source_path, &invalid).errors.is_empty());
        }
        assert!(
            !audit_in("graphit-process/other.rs", source)
                .errors
                .is_empty()
        );
    }

    #[test]
    fn exclusive_rename_path_sdk_call_is_exact_and_private() {
        let lf =
            include_str!("../../crates/graphit-fs/src/exclusive_rename.rs").replace("\r\n", "\n");
        for (line_ending, sdk) in [("LF", lf.clone()), ("CRLF", lf.replace('\n', "\r\n"))] {
            assert!(audit_in("exclusive_rename.rs", &sdk).errors.is_empty());
            assert!(!audit_in("another.rs", &sdk).errors.is_empty());
            let call = sdk
                .rfind("PathCchCanonicalizeEx(")
                .expect("native SDK call");
            let flag = "PATHCCH_ENSURE_IS_EXTENDED_LENGTH_PATH";
            let start = call + sdk[call..].find(flag).expect("native SDK flag argument");
            let mut invalid_flags = sdk.clone();
            // Mutate only the call argument, preserving imports and line endings.
            invalid_flags.replace_range(start..start + flag.len(), "0");
            for (name, invalid) in [
                (
                    "visibility",
                    sdk.replace(
                        "fn extend_windows_rename_path(",
                        "pub fn extend_windows_rename_path(",
                    ),
                ),
                (
                    "output pointer",
                    sdk.replace("output.as_mut_ptr()", "std::ptr::null_mut()"),
                ),
                (
                    "input pointer",
                    sdk.replace("input.as_ptr()", "std::ptr::null()"),
                ),
                ("capacity", sdk.replace("output.len()", "1")),
                ("flags", invalid_flags),
            ] {
                assert!(
                    invalid != sdk,
                    "{line_ending} {name}: mutation did not apply"
                );
                syn::parse_file(&invalid).expect("mutant must remain valid Rust");
                assert!(
                    !audit_in("exclusive_rename.rs", &invalid).errors.is_empty(),
                    "{line_ending} {name}: audit accepted mutant"
                );
            }
        }
    }

    #[test]
    fn wider_exceptions_and_extra_blocks_are_rejected() {
        for code in [
            "#![allow(unsafe_code)]",
            "#[allow(unsafe_code)] mod extra {}",
            "#[allow(unsafe_code)] pub fn set_junction() {}",
            "#[allow(unsafe_code)] fn other() {}",
            "#[cfg_attr(windows, allow(unsafe_code))] mod extra {}",
            "fn other() { unsafe {} }",
            "unsafe fn other() {}",
        ] {
            assert!(!audit(code).errors.is_empty(), "escaped boundary: {code}");
        }
        let call = "DeviceIoControl(file.as_raw_handle(), FSCTL_SET_REPARSE_POINT, buffer.as_ptr().cast(), buffer.len() as u32, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut())";
        let code = format!("#[allow(unsafe_code)] fn set_junction() {{ unsafe {{ {call} }} }}");
        let valid = audit(&code);
        assert!(valid.errors.is_empty());
        assert_eq!((valid.exceptions, valid.blocks), (1, 1));
        for invalid in [
            code.replace("FSCTL_SET_REPARSE_POINT", "FSCTL_GET_REPARSE_POINT"),
            code.replace(
                "file.as_raw_handle()",
                "{ AnotherUnsafeFFI(); file.as_raw_handle() }",
            ),
            "macro_rules! escape { () => { unsafe { other() } }; }".to_owned(),
            format!("mod nested {{ {code} }}"),
            code.replace("unsafe {", "#[allow(unsafe_code)] unsafe {"),
            code.replace(
                "fn set_junction() {",
                "fn set_junction() { unsafe extern \"C\" { fn other(); }",
            ),
            code.replace(
                "fn set_junction() {",
                "fn set_junction() { include!(\"other.rs\");",
            ),
            code.replace(
                "fn set_junction() {",
                "fn set_junction() { external::operation!();",
            ),
        ] {
            assert!(
                !audit(&invalid).errors.is_empty(),
                "escaped native call: {invalid}"
            );
        }
        assert!(
            !audit("#[allow(unsafe_code)] fn set_junction() { unsafe { other() } }")
                .errors
                .is_empty()
        );
    }
    #[test]
    fn process_async_registration_is_private_typed_and_exact() {
        let source = "graphit-process/unix_async_fd.rs";
        let code = include_str!("../../crates/graphit-process/src/unix_async_fd.rs");
        let valid = audit_in(source, code);
        assert!(valid.errors.is_empty(), "{:?}", valid.errors);
        assert_eq!((valid.exceptions, valid.blocks), (1, 1));
        let native_path = Path::new("graphit-process").join("unix_async_fd.rs");
        let native = audit_in(native_path.to_str().unwrap(), code);
        assert!(native.errors.is_empty(), "{:?}", native.errors);
        assert_eq!((native.exceptions, native.blocks), (1, 1));
        assert!(!audit_in("unix_async_fd.rs", code).errors.is_empty());
        for invalid in [
            code.replace("fn register(", "pub fn register("),
            code.replace("fn register(", "pub(super) fn register("),
            code.replace("fd: NonblockingFd", "fd: OtherFd"),
            code.replace("Result<AsyncFd<NonblockingFd>>", "Result<AsyncFd<OtherFd>>"),
            code.replace("AsyncFd::register(fd)", "AsyncFd::register(foreign)"),
            code.replace("unsafe {", "unsafe { unexpected();"),
        ] {
            assert!(!audit_in(source, &invalid).errors.is_empty());
        }
    }

    #[test]
    fn core_and_fs_require_both_crate_safety_attributes() {
        let valid = "#![deny(unsafe_code)] #![forbid(unsafe_op_in_unsafe_fn)]";
        assert!(verify_crate_safety(&syn::parse_file(valid).unwrap()).is_ok());
        for invalid in [
            "#![forbid(unsafe_op_in_unsafe_fn)]",
            "#![deny(unsafe_code)]",
            "#![allow(unsafe_code)] #![forbid(unsafe_op_in_unsafe_fn)]",
            "#![deny(unsafe_code)] #![allow(unsafe_op_in_unsafe_fn)]",
        ] {
            assert!(verify_crate_safety(&syn::parse_file(invalid).unwrap()).is_err());
        }
    }

    #[test]
    fn recursive_core_walk_never_inherits_fs_or_pinned_sdk_exceptions() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let fixture = Fixture(std::env::temp_dir().join(format!(
            "graphit-core-safety-{}-{nonce}",
            std::process::id(),
        )));
        fs::create_dir(&fixture.0).unwrap();
        fs::create_dir(fixture.0.join("nested")).unwrap();
        fs::write(fixture.0.join("nested/safe.rs"), "fn safe() {} ").unwrap();
        let domain = SourceDomain::Core;
        let mut totals = (0, 0);
        inspect_directory(&fixture.0, &fixture.0, domain, &mut totals).unwrap();
        assert_eq!(totals, (0, 0));
        for (path, source) in [
            ("other.rs", "fn unauthorized() { unsafe { other() } }"),
            (
                "nested/hidden.rs",
                "#[allow(unsafe_code)] fn unauthorized() {}",
            ),
            (
                "windows.rs",
                "#[allow(unsafe_code)] fn set_junction() { unsafe { DeviceIoControl(file.as_raw_handle(), FSCTL_SET_REPARSE_POINT, buffer.as_ptr().cast(), buffer.len() as u32, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut()) } }",
            ),
            ("manual.rs", "unsafe extern \"system\" { fn manual(); }"),
            (
                "macro.rs",
                "macro_rules! laundering { () => { unsafe { other() } }; }",
            ),
            ("blanket.rs", "#![allow(unsafe_code)]"),
        ] {
            let path = fixture.0.join(path);
            fs::write(&path, source).unwrap();
            assert!(
                inspect_directory(&fixture.0, &fixture.0, domain, &mut (0, 0)).is_err(),
                "escaped {}",
                path.display()
            );
            fs::remove_file(path).unwrap();
        }
    }
}
