use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use bindgen::{Formatter, RustEdition, RustTarget};

/// Older SDKs lack functions the committed bindings expose, so generating from one would drop
/// them. Raise this when regenerating from a newer SDK.
const MIN_SDK: (u32, u32) = (26, 5);

/// Rust supports nothing older, so availability at or below this goes unmentioned.
const OLDEST_SUPPORTED_MACOS: (u32, u32) = (10, 12);

const WRAPPER: &str = "#include <xpc/xpc.h>\n";

/// Functions that hand the caller a reference without `XPC_RETURNS_RETAINED`. `xpc_retain`
/// returns its argument with one more reference.
const RETAINED_WITHOUT_ATTRIBUTE: &[&str] = &["xpc_retain"];

#[derive(Default)]
struct Decl {
    introduced: Option<(u32, u32)>,
    block_signature: Option<String>,
    function: Option<Function>,
    /// Set on typedefs that name an XPC object, such as `xpc_connection_t`.
    xpc_object: bool,
    returns_retained: bool,
}

struct Function {
    /// The C return type without nullability, such as `xpc_object_t`.
    returns: String,
    returns_nullability: Option<Nullability>,
    params: Vec<Param>,
}

struct Param {
    pointer: bool,
    nullability: Option<Nullability>,
}

#[derive(Clone, Copy, PartialEq)]
enum Nullability {
    Nonnull,
    Nullable,
}

fn main() {
    let sdk_path = xcrun(&["--sdk", "macosx", "--show-sdk-path"]);
    let sdk_version = xcrun(&["--sdk", "macosx", "--show-sdk-version"]);
    assert!(
        parse_version(&sdk_version) >= Some(MIN_SDK),
        "the selected SDK is {sdk_version}, but the bindings need {}.{} or newer",
        MIN_SDK.0,
        MIN_SDK.1,
    );

    let target = env::args().nth(1);
    let mut clang_args = vec![
        "-isysroot".to_owned(),
        sdk_path.clone(),
        "-fblocks".to_owned(),
    ];
    if let Some(target) = &target {
        clang_args.push(format!("--target={target}"));
    }

    let bindings = bindgen::Builder::default()
        .header_contents("wrapper.h", WRAPPER)
        .clang_args(&clang_args)
        .allowlist_file(".*/xpc/[^/]+\\.h")
        // `va_list` differs between arm64 and x86_64, and Rust can't build one on stable
        .blocklist_function("xpc_string_create_with_format_and_arguments")
        .blocklist_type("va_list|__builtin_va_list|__va_list_tag")
        .prepend_enum_name(false)
        // `header_docs` converts the HeaderDoc comments, which bindgen would copy raw
        .generate_comments(false)
        .raw_line(format!(
            "// Generated from the macOS {sdk_version} SDK by libxpc-sys/generate."
        ))
        .rust_target(RustTarget::stable(90, 0).expect("1.90 is a known stable release"))
        .rust_edition(RustEdition::Edition2024)
        .use_core()
        .layout_tests(false)
        .merge_extern_blocks(true)
        .sort_semantically(true)
        .formatter(Formatter::Prettyplease)
        .generate()
        .expect("bindgen should parse the XPC headers");

    let source = retype_activity_states(&bindings.to_string());
    assert!(
        !source.contains("_bindgen_ty_"),
        "an anonymous enum's type leaked into the bindings; give its constants a real type",
    );
    let source = size_global_types(&source);
    let docs = header_docs(&sdk_path, &source);
    let source = annotate(&source, &clang_decls(&clang_args), &docs);

    let out = match target {
        Some(target) => env::temp_dir().join(format!("libxpc-sys-{target}.rs")),
        // Read at run time, because `env!` would keep the path from whichever build compiled the
        // generator
        None => PathBuf::from(
            env::var_os("CARGO_MANIFEST_DIR").expect("run the generator with cargo run"),
        )
        .join("../src/bindings.rs"),
    };
    fs::write(&out, source).expect("bindings should be writable");
    println!("wrote {}", out.display());
}

fn xcrun(args: &[&str]) -> String {
    let out = Command::new("xcrun")
        .args(args)
        .output()
        .expect("xcrun should run");
    assert!(out.status.success(), "xcrun {args:?} failed");
    String::from_utf8(out.stdout)
        .expect("xcrun output should be UTF-8")
        .trim()
        .to_owned()
}

fn parse_version(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().map_or(Some(0), |minor| minor.parse().ok())?;
    Some((major, minor))
}

/// Reads availability, block signatures, nullability and ownership from clang's declaration
/// dumps, since bindgen keeps none of them. The `xpc_` filter misses the `XPC_ACTIVITY_*` globals
/// and the `dispatch_block_t` that the XPC headers use.
fn clang_decls(clang_args: &[String]) -> HashMap<String, Decl> {
    let wrapper = env::temp_dir().join("libxpc-sys-wrapper.h");
    fs::write(&wrapper, WRAPPER).expect("wrapper header should be writable");

    let mut decls: HashMap<String, Decl> = HashMap::new();
    for filter in ["xpc_", "XPC_", "dispatch_block_t"] {
        read_decls(&ast_dump(clang_args, &wrapper, "c", filter), &mut decls);
    }
    read_ownership(
        &ast_dump(clang_args, &wrapper, "objective-c", "xpc_"),
        &mut decls,
    );

    for name in RETAINED_WITHOUT_ATTRIBUTE {
        let decl = decls.get_mut(*name).filter(|decl| decl.function.is_some());
        decl.unwrap_or_else(|| panic!("{name} should be a function"))
            .returns_retained = true;
    }
    decls
}

fn ast_dump(clang_args: &[String], wrapper: &Path, language: &str, filter: &str) -> String {
    let out = Command::new("xcrun")
        .args([
            "clang",
            "-fsyntax-only",
            "-x",
            language,
            "-fno-color-diagnostics",
        ])
        .args(clang_args)
        .args([
            "-Xclang",
            "-ast-dump",
            "-Xclang",
            &format!("-ast-dump-filter={filter}"),
        ])
        .arg(wrapper)
        .output()
        .expect("clang should run");
    assert!(
        out.status.success(),
        "clang failed to parse the XPC headers as {language}"
    );
    String::from_utf8(out.stdout).expect("clang output should be UTF-8")
}

fn sections(dump: &str) -> impl Iterator<Item = (&str, &str)> {
    dump.split("Dumping ")
        .skip(1)
        .filter_map(|section| section.split_once(":\n"))
}

fn read_decls(dump: &str, decls: &mut HashMap<String, Decl>) {
    for (name, body) in sections(dump) {
        let decl = decls.entry(name.to_owned()).or_default();

        let head = body.lines().next().unwrap_or_default();
        if head.starts_with("TypedefDecl") && head.contains("(^)") {
            decl.block_signature = declared_type(name, head)
                .map(|signature| signature.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        if head.starts_with("FunctionDecl") {
            decl.function = declared_type(name, head).map(|ty| read_function(ty, body));
        }

        for line in body
            .lines()
            .filter(|line| line.contains("AvailabilityAttr"))
        {
            let mut words = line.split_whitespace().skip_while(|word| *word != "macos");
            if let Some(introduced) = words.nth(1).and_then(parse_version) {
                decl.introduced = Some(
                    decl.introduced
                        .map_or(introduced, |seen| seen.max(introduced)),
                );
            }
        }
    }
}

fn declared_type<'a>(name: &str, head: &'a str) -> Option<&'a str> {
    head.split_once(&format!(" {name} '"))
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(ty, _)| ty)
}

/// Reads nullability from a C function type, such as
/// `xpc_object_t _Nullable (xpc_object_t _Nonnull, const char * _Nonnull)`, and the parameter
/// declarations under it.
fn read_function(ty: &str, body: &str) -> Function {
    let returns = ty.split_once('(').map_or(ty, |(returns, _)| returns);
    let params = body
        .lines()
        .filter(|line| line.starts_with("|-ParmVarDecl") || line.starts_with("`-ParmVarDecl"))
        .map(|line| {
            let mut types = line.split('\'').skip(1).step_by(2);
            let ty = types.next().expect("a parameter should have a type");
            let canonical = types.next().unwrap_or(ty);
            Param {
                pointer: canonical.contains(['*', '^']),
                nullability: outer_nullability(ty),
            }
        })
        .collect();

    let base = returns
        .split_whitespace()
        .filter(|word| !NULLABILITY.contains(word));
    Function {
        returns: base.collect::<Vec<_>>().join(" "),
        returns_nullability: outer_nullability(returns),
        params,
    }
}

const NULLABILITY: [&str; 4] = [
    "_Nonnull",
    "_Nullable",
    "_Nullable_result",
    "_Null_unspecified",
];

/// The qualifier after the last `*` applies to the outermost pointer. `_Null_unspecified` reads as
/// no nullability.
fn outer_nullability(ty: &str) -> Option<Nullability> {
    let outer = ty.rsplit_once('*').map_or(ty, |(_, outer)| outer);
    outer.split_whitespace().find_map(|word| match word {
        "_Nonnull" => Some(Nullability::Nonnull),
        "_Nullable" | "_Nullable_result" => Some(Nullability::Nullable),
        _ => None,
    })
}

/// Clang only shows XPC object types and `XPC_RETURNS_RETAINED` in Objective-C, where an XPC
/// object is an `NSObject` pointer and the macro expands to `ns_returns_retained`.
fn read_ownership(dump: &str, decls: &mut HashMap<String, Decl>) {
    for (name, body) in sections(dump) {
        let decl = decls.entry(name.to_owned()).or_default();
        let head = body.lines().next().unwrap_or_default();
        if head.starts_with("TypedefDecl") {
            let canonical = head.split('\'').skip(1).step_by(2).last();
            decl.xpc_object |= canonical.is_some_and(|ty| ty.starts_with("NSObject<OS_xpc_"));
        }
        decl.returns_retained |= body.contains("NSReturnsRetainedAttr");
    }
}

/// C declares the activity states in an anonymous enum, but they are values of
/// `xpc_activity_state_t`, a `long`.
fn retype_activity_states(source: &str) -> String {
    let mut anonymous = None;
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        if let Some(rest) = line.strip_prefix("pub const XPC_ACTIVITY_STATE_") {
            let (name, rest) = rest.split_once(": ").expect("constant should have a type");
            let (ty, value) = rest
                .split_once(" = ")
                .expect("constant should have a value");
            anonymous = Some(ty.to_owned());
            out.push_str(&format!(
                "pub const XPC_ACTIVITY_STATE_{name}: xpc_activity_state_t = {value}\n"
            ));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }

    let anonymous = anonymous.expect("the activity states should be in the bindings");
    let alias = format!("pub type {anonymous} = ");
    out.lines()
        .filter(|line| !line.starts_with(&alias))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// LLVM may give distinct zero-sized globals the same address, so it can't fold comparisons
/// between them, such as a type check against several `_xpc_type_*` globals. The globals are
/// real, larger objects, so their opaque types can soundly claim one byte.
fn size_global_types(source: &str) -> String {
    let global_types: HashSet<&str> = source
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("pub static "))
        .filter_map(|rest| {
            rest.split_once(": ")
                .map(|(_, ty)| ty.trim_end_matches(';'))
        })
        .collect();

    let mut sized = 0;
    let mut in_global_type = false;
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        if let Some(name) = line
            .strip_prefix("pub struct ")
            .and_then(|rest| rest.strip_suffix(" {"))
        {
            in_global_type = global_types.contains(name);
        }
        if in_global_type && line.trim() == "_unused: [u8; 0]," {
            out.push_str(&line.replace("[u8; 0]", "[u8; 1]"));
            sized += 1;
            in_global_type = false;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    assert!(sized > 0, "found no opaque global types to size");
    out
}

/// The text of a HeaderDoc comment for one item, as Markdown lines.
#[derive(Default)]
struct HeaderDoc {
    description: Vec<String>,
    params: Vec<(String, Vec<String>)>,
    returns: Vec<String>,
    see: Vec<String>,
}

enum Section {
    Description,
    Param,
    Returns,
    See,
}

/// HeaderDoc names that differ from the declaration they document.
const RENAMED_DOCS: &[(&str, &str)] = &[("xpc_finalizer_f", "xpc_finalizer_t")];

/// Documented names without a binding. `lib.rs` defines `XPC_ARRAY_APPEND`, libxpc doesn't export
/// `xpc_debugger_api_misuse_info`, and the bindings leave out the `va_list` function.
const UNBOUND_DOCS: &[&str] = &[
    "XPC_ARRAY_APPEND",
    "xpc_debugger_api_misuse_info",
    "xpc_string_create_with_format_and_arguments",
];

const ITEM_PREFIXES: [&str; 6] = [
    "pub fn ",
    "pub static mut ",
    "pub static ",
    "pub type ",
    "pub const ",
    "pub struct ",
];

/// The declaration prefix and name of the item a line of the bindings declares.
fn item(line: &str) -> Option<(&'static str, &str)> {
    let trimmed = line.trim_start();
    ITEM_PREFIXES.into_iter().find_map(|prefix| {
        let rest = trimmed.strip_prefix(prefix)?;
        let name = rest
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()?;
        Some((prefix, name))
    })
}

/// Reads the XPC headers' HeaderDoc comments, keyed by the binding each documents.
fn header_docs(sdk_path: &str, source: &str) -> HashMap<String, HeaderDoc> {
    let items: HashSet<&str> = source
        .lines()
        .filter_map(item)
        .map(|(_, name)| name)
        .collect();
    let mut headers: Vec<PathBuf> = fs::read_dir(Path::new(sdk_path).join("usr/include/xpc"))
        .expect("the SDK should have XPC headers")
        .map(|entry| entry.expect("the XPC headers should be listable").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "h"))
        .collect();
    headers.sort();

    let mut docs = HashMap::new();
    for header in headers {
        let header = fs::read_to_string(header).expect("the XPC headers should be readable");
        let comments = header
            .split("/*!")
            .skip(1)
            .filter_map(|rest| Some(rest.split_once("*/")?.0));
        for (name, raw) in comments.flat_map(parse_header_doc) {
            let Some(item) = resolve(&name, &items) else {
                assert!(
                    UNBOUND_DOCS.contains(&name.as_str()),
                    "the headers document {name}, which has no binding"
                );
                continue;
            };
            let doc = HeaderDoc {
                description: markdown(&raw.description, &items, item),
                params: raw
                    .params
                    .iter()
                    .map(|(param, text)| (param.clone(), markdown(text, &items, item)))
                    .collect(),
                returns: markdown(&raw.returns, &items, item),
                see: raw
                    .see
                    .iter()
                    .map(|see| see.trim())
                    .filter(|see| !see.is_empty())
                    .map(|see| link_items(see, &items, item))
                    .collect(),
            };
            assert!(
                docs.insert(item.to_owned(), doc).is_none(),
                "the headers document {name} twice"
            );
        }
    }
    docs
}

/// Splits a HeaderDoc comment into the items it documents. A tag such as `@function` names the
/// item, and `@const` tags after it document an enum's constants.
fn parse_header_doc(comment: &str) -> Vec<(String, HeaderDoc)> {
    let mut docs: Vec<(String, HeaderDoc)> = Vec::new();
    let mut section = Section::Description;
    for line in comment.lines() {
        let line = line.trim_start();
        let line = line.strip_prefix('*').unwrap_or(line);
        let line = line.strip_prefix(' ').unwrap_or(line);
        let (tag, rest) = match line.trim_start().strip_prefix('@') {
            Some(tagged) => tagged
                .split_once(char::is_whitespace)
                .unwrap_or((tagged, "")),
            None => ("", line),
        };
        let (word, after_word) = rest
            .trim_start()
            .split_once(char::is_whitespace)
            .unwrap_or((rest.trim(), ""));

        let text = match tag {
            "parseOnly" => return Vec::new(),
            "function" | "typedef" | "define" | "enum" | "const" | "constant" => {
                docs.push((word.to_owned(), HeaderDoc::default()));
                section = Section::Description;
                after_word
            }
            _ if docs.is_empty() => continue,
            "param" => {
                let (_, doc) = docs.last_mut().expect("checked above");
                doc.params.push((word.to_owned(), Vec::new()));
                section = Section::Param;
                after_word
            }
            "abstract" | "discussion" => {
                section = Section::Description;
                rest
            }
            "result" | "return" => {
                section = Section::Returns;
                rest
            }
            "see" => {
                section = Section::See;
                rest
            }
            _ => line,
        };

        let (_, doc) = docs.last_mut().expect("checked above");
        let lines = match section {
            Section::Description => &mut doc.description,
            Section::Param => &mut doc.params.last_mut().expect("set with the section").1,
            Section::Returns => &mut doc.returns,
            Section::See => &mut doc.see,
        };
        if tag == "discussion" {
            lines.push(String::new());
        }
        lines.push(text.to_owned());
    }
    docs
}

/// Finds the binding a C name refers to. A macro for a global, such as `XPC_TYPE_DICTIONARY`,
/// refers to the global's binding, `_xpc_type_dictionary`.
fn resolve<'a>(name: &str, items: &HashSet<&'a str>) -> Option<&'a str> {
    let name = RENAMED_DOCS
        .iter()
        .find(|(from, _)| *from == name)
        .map_or(name, |(_, to)| to);
    let macro_like = name
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    items
        .get(name)
        .or_else(|| {
            macro_like
                .then(|| items.get(format!("_{}", name.to_lowercase()).as_str()))
                .flatten()
        })
        .copied()
}

/// Converts HeaderDoc text to Markdown lines that link the bindings they name.
fn markdown(text: &[String], items: &HashSet<&str>, own: &str) -> Vec<String> {
    let mut fenced = false;
    let mut lines: Vec<String> = Vec::new();
    for line in text {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            fenced = !fenced;
            lines.push(trimmed.to_owned());
        } else if fenced {
            lines.push(line.trim_end().to_owned());
        } else if !trimmed.is_empty() {
            let line = header_links(trimmed)
                .replace("<code>", "`")
                .replace("</code>", "`");
            lines.push(link_items(&line, items, own));
        } else if lines.last().is_some_and(|last| !last.is_empty()) {
            lines.push(String::new());
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// Turns each `{@link name}` into a code span.
fn header_links(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once("{@link") {
        let (target, after) = after
            .split_once('}')
            .expect("a HeaderDoc link should close on its line");
        out.push_str(&format!("{before}`{}`", target.trim()));
        rest = after;
    }
    out + rest
}

/// Links the code spans and bare names that refer to a binding other than `own`, and wraps bare
/// URLs so rustdoc links them.
fn link_items(line: &str, items: &HashSet<&str>, own: &str) -> String {
    if line.matches('`').count() % 2 == 1 {
        return line.to_owned();
    }
    let mut out = String::new();
    for (i, part) in line.split('`').enumerate() {
        if i % 2 == 1 {
            out.push_str(&link(part, items, own).unwrap_or_else(|| format!("`{part}`")));
            continue;
        }
        let mut rest = part;
        while let Some(start) = rest.find(|c: char| c.is_ascii_alphabetic() || c == '_') {
            out.push_str(&rest[..start]);
            rest = &rest[start..];
            let end = if rest.starts_with("https://") || rest.starts_with("http://") {
                let url = rest.split(char::is_whitespace).next().unwrap_or(rest);
                let url = url.trim_end_matches(['.', ',', ')']);
                out.push_str(&format!("<{url}>"));
                url.len()
            } else {
                let mut end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                let wildcard = rest[end..].starts_with('*');
                end += usize::from(wildcard);
                if rest[end..].starts_with("()") {
                    end += 2;
                }

                // A wildcard, such as `XPC_ERROR_*`, names a family of items rather than one
                let name = &rest[..end];
                out.push_str(&if wildcard {
                    format!("`{name}`")
                } else {
                    link(name, items, own).unwrap_or_else(|| name.to_owned())
                });
                end
            };
            rest = &rest[end..];
        }
        out.push_str(rest);
    }
    out
}

/// A link to the binding `text` names, or a code span when it names `own`.
fn link(text: &str, items: &HashSet<&str>, own: &str) -> Option<String> {
    let target = resolve(text.strip_suffix("()").unwrap_or(text), items)?;
    Some(if target == own {
        format!("`{text}`")
    } else if target == text {
        format!("[`{text}`]")
    } else {
        format!("[`{text}`]({target})")
    })
}

fn annotate(
    source: &str,
    decls: &HashMap<String, Decl>,
    docs: &HashMap<String, HeaderDoc>,
) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let mut out = String::with_capacity(source.len());
    for (i, line) in lines.iter().enumerate() {
        if let Some((prefix, name)) = item(line).filter(|(prefix, _)| *prefix != "pub struct ") {
            let indent = &line[..line.len() - line.trim_start().len()];
            for doc in item_doc(prefix, name, decls, docs.get(name), &lines[i..]) {
                let doc = if doc.is_empty() {
                    doc
                } else {
                    format!(" {doc}")
                };
                out.push_str(&format!("{indent}#[doc = {doc:?}]\n"));
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Lays out an item's docs as its header text, generated notes and links, then `# Parameters` and
/// `# Returns` sections. `source` starts at the item's declaration in the bindings.
fn item_doc(
    prefix: &str,
    name: &str,
    decls: &HashMap<String, Decl>,
    header: Option<&HeaderDoc>,
    source: &[&str],
) -> Vec<String> {
    let linked = matches!(prefix, "pub fn " | "pub static " | "pub static mut ");
    let decl = decls.get(name);
    assert!(
        decl.is_some() || !linked,
        "clang dumped no {name}, so widen the dump filters"
    );
    let function = decl.and_then(|decl| decl.function.as_ref());
    let names = if function.is_some() {
        param_names(source)
    } else {
        Vec::new()
    };

    let mut doc = Vec::new();
    let mut see = Vec::new();
    if let Some(header) = header {
        paragraph(&mut doc, header.description.clone());
        see.extend(header.see.iter().cloned());
    }
    if let Some(decl) = decl {
        paragraph(&mut doc, notes(decl, linked));
    }
    if let Some(url) = apple_url(prefix, name, source) {
        see.push(format!("[Apple's documentation]({url})"));
    }
    if !see.is_empty() {
        paragraph(&mut doc, vec![format!("See also {}.", prose_list(&see))]);
    }

    let params = header.map_or_else(Vec::new, |header| param_list(&header.params, &names));
    let params_note = function.and_then(|function| params_note(function, &names));
    section(
        &mut doc,
        "Parameters",
        [params, params_note.into_iter().collect()],
    );

    let returns = header.map_or_else(Vec::new, |header| header.returns.clone());
    let explained = returns.iter().any(|line| line.contains("xpc_release"));
    let returns_notes = decl
        .zip(function)
        .map_or_else(Vec::new, |(decl, function)| {
            returns_notes(decl, function, decls, explained)
        });
    section(&mut doc, "Returns", [returns, returns_notes]);
    doc
}

fn paragraph(doc: &mut Vec<String>, lines: Vec<String>) {
    if lines.is_empty() {
        return;
    }
    if !doc.is_empty() {
        doc.push(String::new());
    }
    doc.extend(lines);
}

fn section<const N: usize>(doc: &mut Vec<String>, heading: &str, paragraphs: [Vec<String>; N]) {
    if paragraphs.iter().all(Vec::is_empty) {
        return;
    }
    paragraph(doc, vec![format!("# {heading}")]);
    for lines in paragraphs {
        paragraph(doc, lines);
    }
}

/// Bindgen renames a C parameter that is a Rust keyword, such as `type` to `type_`, so the list
/// uses the Rust names.
fn param_list(params: &[(String, Vec<String>)], names: &[String]) -> Vec<String> {
    let mut list = Vec::new();
    for (name, text) in params {
        let renamed = format!("{name}_");
        let name = if !names.contains(name) && names.contains(&renamed) {
            &renamed
        } else {
            name
        };
        let mut text = text.iter();
        list.push(match text.next() {
            Some(first) => format!("- `{name}`: {first}"),
            None => format!("- `{name}`"),
        });
        list.extend(text.map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("  {line}")
            }
        }));
    }
    list
}

/// The functions whose Apple page uses the bare name, because Swift doesn't import them.
const BARE_PAGES: &[&str] = &[
    "xpc_connection_set_peer_requirement",
    "xpc_listener_activate",
    "xpc_listener_cancel",
    "xpc_listener_copy_description",
    "xpc_listener_create",
    "xpc_listener_reject_peer",
    "xpc_listener_set_peer_requirement",
    "xpc_peer_requirement_create_entitlement_exists",
    "xpc_peer_requirement_create_entitlement_matches_value",
    "xpc_peer_requirement_create_lwcr",
    "xpc_peer_requirement_create_platform_identity",
    "xpc_peer_requirement_create_team_identity",
    "xpc_peer_requirement_match_received_message",
    "xpc_session_set_peer_requirement",
    "xpc_string_create_with_format",
];

/// Apple names a function's page after its Swift selector, with one `_:` per parameter, except for
/// [`BARE_PAGES`]. A global's page is its lowercased C macro name plus `-c.macro`, except
/// `xpc_type_session`. Apple has no page for session types, system typedefs or constants.
/// `source` starts at the item's declaration in the bindings.
fn apple_url(prefix: &str, name: &str, source: &[&str]) -> Option<String> {
    let name = name.to_lowercase();
    let page = match prefix {
        "pub fn " => {
            if BARE_PAGES.contains(&name.as_str()) {
                name
            } else {
                format!("{name}({})", "_:".repeat(param_names(source).len()))
            }
        }
        "pub static " | "pub static mut " => match name.strip_prefix('_') {
            Some("xpc_type_session") => "xpc_type_session".to_owned(),
            Some(global) => format!("{global}-c.macro"),
            None => name,
        },
        "pub type " if name.starts_with("xpc_") && !name.starts_with("xpc_session_") => name,
        _ => return None,
    };
    Some(format!(
        "https://developer.apple.com/documentation/xpc/{page}?language=objc"
    ))
}

fn notes(decl: &Decl, linked: bool) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(signature) = &decl.block_signature {
        notes.push(format!(
            "This type points to a block of C type `{signature}`."
        ));
    }
    match decl.introduced {
        Some((major, minor)) if (major, minor) > OLDEST_SUPPORTED_MACOS => {
            notes.push(format!("Available on macOS {major}.{minor} and later."));
        }
        None if linked => {
            notes.push("The SDK headers give no macOS availability for this item.".to_owned())
        }
        _ => {}
    }
    notes
}

/// `explained` is set when the header's text already says who releases the returned object.
fn returns_notes(
    decl: &Decl,
    function: &Function,
    decls: &HashMap<String, Decl>,
    explained: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    if !explained && decls.get(&function.returns).is_some_and(|ty| ty.xpc_object) {
        notes.push(if decl.returns_retained {
            "The caller must release the returned object with [`xpc_release`].".to_owned()
        } else {
            "The returned object is borrowed, so the caller must not release it.".to_owned()
        });
    }
    if function.returns_nullability == Some(Nullability::Nullable) {
        notes.push("The returned pointer may be null.".to_owned());
    }
    notes
}

/// `names` are the function's parameters in the bindings.
fn params_note(function: &Function, names: &[String]) -> Option<String> {
    assert_eq!(
        names.len(),
        function.params.len(),
        "bindgen and clang disagree on a function's parameters"
    );
    let pointers: Vec<_> = names
        .iter()
        .zip(&function.params)
        .filter(|(_, param)| param.pointer)
        .collect();

    // An unannotated pointer might be nullable, so any note about the others could be wrong
    if pointers.is_empty()
        || pointers
            .iter()
            .any(|(_, param)| param.nullability.is_none())
    {
        return None;
    }
    let nullable: Vec<_> = pointers
        .iter()
        .filter(|(_, param)| param.nullability == Some(Nullability::Nullable))
        .map(|(name, _)| format!("`{name}`"))
        .collect();
    Some(match nullable.len() {
        0 => "Pointer parameters must not be null.".to_owned(),
        n if n == pointers.len() => format!("{} may be null.", prose_list(&nullable)),
        _ => format!(
            "{} may be null, but other pointer parameters must not be.",
            prose_list(&nullable)
        ),
    })
}

/// `source` starts at the function's declaration in the bindings.
fn param_names(source: &[&str]) -> Vec<String> {
    let mut depth = 0;
    let mut params = Vec::new();
    let mut param = String::new();
    for c in source.iter().flat_map(|line| line.chars()) {
        match c {
            '(' => depth += 1,
            ')' if depth == 1 => break,
            ')' => depth -= 1,
            ',' if depth == 1 => params.push(std::mem::take(&mut param)),
            _ if depth > 0 => param.push(c),
            _ => {}
        }
    }
    params.push(param);
    params
        .iter()
        .filter_map(|param| Some(param.split_once(':')?.0.trim().to_owned()))
        .collect()
}

fn prose_list(items: &[String]) -> String {
    match items {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => items.concat(),
    }
}
