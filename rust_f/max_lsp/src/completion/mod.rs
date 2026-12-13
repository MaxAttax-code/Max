//! # How a completion request is answered
//!
//! 1. VS Code sends `textDocument/completion` with a document URI and a cursor [`Position`].
//!    `Backend::completion` (in `main.rs`) looks up the document text and calls [`complete`].
//! 2. [`context::line_prefix`] cuts the cursor's line off at the cursor. Nothing after the cursor matters for autocompletion.
//! 3. [`context::context`] lexes **only that prefix** and decides what kind of thing is being typed
//!    (a member after a dot, a type after `as`, a task kind after `define`, etc...). The result is a
//!    [`Context`] that is used to determine what should be suggested.
//! 4. `complete` builds the item list for that context. On the different contexts:
//!    - `Member`: parse the **whole document** into a [`scope::Scope`], resolve the first name of
//!      the chain to a type, follow the rest of the chain through the native registry, and list the
//!      members of the type it ends on.
//!    - `TypeName`: the built-in types plus the file's enums.
//!    - `TaskKind` / `General`: fixed lists that are always the same.
//! 5. We always return the *complete* list for the context. VS Code filters it by whatever the user
//!    has already typed, so we never have to look at the partly typed word ourselves.
//!
//! ## Why the prefix and the whole document are treated differently
//! The prefix is lexed alone so a half-finished line *elsewhere* can never break the context
//! decision. The scope needs the whole document, because variables are declared on earlier lines,
//! and it uses the parser's error recovery so one bad statement only costs that statement.

use std::{collections::{HashMap, HashSet}, path::PathBuf, sync::{Arc, LazyLock}};

use max_compiler::ast::{EnumMember, InterfaceDefinition, ObjectLikeDefinition, ReprInformation};
use max_runtime::natives::NativeRegistry;
use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind, Documentation, MarkupContent, Position};
use crate::{completion::{context::{Context, ValueTarget, complete_member, context, line_prefix}, scope::{MemberTy, Scope, Symbol}}, documents::{Document, ModuleCache, scope_at}};

mod context;
pub mod scope;

/// Represents a Vector of `CompletionItem`s
pub type Completables = Vec<CompletionItem>;

/// Creates a completion item from the given label, detail and kind ([`CompletionItemKind`]).
/// If the detail is an empty String after `into()`, it is regarded as None in the `CompletionItem` creation,
/// meaning no details screen even pops up.
fn create_completion_item(label: impl Into<String>, detail: impl Into<String>, kind: CompletionItemKind) -> CompletionItem {
    let detail = detail.into();
    let detail: Option<String> = if detail.is_empty() {
        None
    } else { Some(detail) };

    CompletionItem {
        label: label.into(), detail, kind: Some(kind),
        ..Default::default()
    }
}

fn documented_completion_item(label: impl Into<String>, detail: impl Into<String>, documentation: impl Into<String>, kind: CompletionItemKind) -> CompletionItem {
    let detail = detail.into();
    let detail: Option<String> = if detail.is_empty() {
        None
    } else { Some(detail) };

    CompletionItem {
        label: label.into(), detail,
        documentation: Some(Documentation::MarkupContent(MarkupContent {
            kind: tower_lsp::lsp_types::MarkupKind::Markdown, value: documentation.into()
        })),
        kind: Some(kind),
        ..Default::default()
    }
}

/// Creates a completion item from a list of documentation text. `new_lines_count` is the number of newlines
/// that seperates each documentation string; It is 1 if omitted. 
// fn list_doc_completion_item(label: impl Into<String>, detail: impl Into<String>, documentation: Vec<impl Into<String>>,
//                             kind: CompletionItemKind, new_lines_count: Option<u64>) -> CompletionItem
// {
//     let detail = detail.into();
//     let detail: Option<String> = if detail.is_empty() {
//         None
//     } else { Some(detail) };
//     let documentation: Vec<String> = documentation.into_iter().map(|doc| doc.into()).collect();

//     let new_lines_count = new_lines_count.unwrap_or(1);
//     let mut seperator = String::new();
//     for _ in 0..new_lines_count {
//         // Add a newline for each count requested
//         seperator += "\n";
//     }

//     let value = documentation.join(&seperator);

//     CompletionItem {
//         label: label.into(), detail,
//         documentation: Some(Documentation::MarkupContent(MarkupContent {
//             kind: tower_lsp::lsp_types::MarkupKind::Markdown, value: value
//         })),
//         kind: Some(kind),
//         ..Default::default()
//     }
// }

/// Creates a vector of `CompletionItem`s using a given vector of (label, detail, kind)
fn from_comp_items(items: Vec<(impl Into<String>, impl Into<String>, Option<impl Into<String>>, CompletionItemKind)>) -> Completables {
    let mut completion_items: Completables = Vec::new();
    for (label, detail, documentive, kind) in items {
        if let Some(documentation) = documentive {
            completion_items.push(documented_completion_item(label, detail, documentation, kind));
        } else {
            completion_items.push(create_completion_item(label, detail, kind));
        }
    }
    completion_items
}

/// All the defined types in Max with their label and details are stored here.
/// The items live in a `LazyLock`, so they're built once on first use and then only cloned per
/// request. They never change at runtime.
static TYPE_NAME_ITEMS: LazyLock<Completables> = LazyLock::new(|| {
    from_comp_items(vec![
        ("int", "The Integer Type", Some("An integer in Max, up to *64-bit* and signed"), CompletionItemKind::TYPE_PARAMETER),
        ("float", "The Float Type", Some("A float in Max, up to *64-bit* and signed"), CompletionItemKind::TYPE_PARAMETER),
        ("string", "The String Type", Some("A string max in Max, indicated by double quotations. Almost all types can be transformed into a string representation"), CompletionItemKind::TYPE_PARAMETER),
        ("boolean", "The Boolean Type", Some("A boolean in Max, can be either true, false, or possible"), CompletionItemKind::TYPE_PARAMETER),
        ("list", "The List Collection Type", Some("A collection of other types in one type. This can hold an element type"), CompletionItemKind::TYPE_PARAMETER),
        ("dictionary", "The Dictionary Collection Type", Some("A collection of keys and values, each being their own individual type"), CompletionItemKind::TYPE_PARAMETER),
    ])
});

/// All the defined task types in Max, they are regarded as Type parameters as well
static TASK_TYPE_NAME_ITEMS: LazyLock<Completables> = LazyLock::new(|| {
    from_comp_items(vec![
        ("function", "The Function Tasktype", Some("A function task that can be called and passed arguments into"), CompletionItemKind::TYPE_PARAMETER),
        ("coroutine", "The Coroutine Tasktype", Some("A coroutine task that can be called run, pause, cancel, or terminate on, and can *yield* values"), CompletionItemKind::TYPE_PARAMETER),
        ("event", "The Event Tasktype", Some("An event task that can be created in **multiple partials**, and emitted to call *all* partials in order"), CompletionItemKind::TYPE_PARAMETER),
        ("native", "A keyword used to define a native Max task", None, CompletionItemKind::TYPE_PARAMETER),
    ])
});

/// All the defined modal types in Max. They are regarded as Type parameters
static MODEL_TYPE_NAME_ITEMS: LazyLock<Completables> = LazyLock::new(|| {
    from_comp_items(vec![
        ("object", "The Object Modeltype", Some("An object model that can hold fields and tasks, and constructed as a value. \
        Objects allow *static* members, which can be accessed by instances or this object definition directly"),
        CompletionItemKind::TYPE_PARAMETER),
        ("struct", "The Structure Modeltype", Some("A struct model that can hold fields and tasks, and constructed as a value. \
        Structs can **not** hold static members, and are better suited for collecting data into one representation"),
        CompletionItemKind::TYPE_PARAMETER),
        ("interface", "The Interface Modeltype", Some("An interface model that holds abstract fields and tasks, and can be *extended* from by other model types."),
        CompletionItemKind::TYPE_PARAMETER),
        ("repr", "The Representation Modeltype", Some("A repr model (for *representation*) that represents a type with the given name."),
        CompletionItemKind::TYPE_PARAMETER)
    ])
});

static ATTRIBUTE_NAME_ITEMS: LazyLock<Completables> = LazyLock::new(|| {
    from_comp_items(vec![
        ("public", "The Public Attribute", Some("Attributes publicity; The member can be seen and accessed outside the model"), CompletionItemKind::KEYWORD),
        ("private", "The Private Attribute", Some("Attributes privacy; The member can only be seen and accessed inside the model"), CompletionItemKind::KEYWORD),
        ("protected", "The Protected Attribute", Some("Attributes protection; The member can only be seen and accessed inside the model and it's inheritors"), CompletionItemKind::KEYWORD),
        ("static", "The Static Attribute", Some("Attributes stasis; A field member holds the same value across all instances of this model. A task member can only be called with \
        the object definition name, and can only access static members inside the model."), CompletionItemKind::KEYWORD),
    ])
});

static DECLARATION_MODIFIER_NAME_ITEMS: LazyLock<Completables> = LazyLock::new(|| {
    from_comp_items(vec![
        ("monic", "The Monic Modifier", Some("Prevents the value from being transferred"), CompletionItemKind::KEYWORD),
        ("fixed", "The Fixed Modifier", Some("Fixes the variable to its initially assigned value. Fixed variables must always be assigned an inital value"), CompletionItemKind::KEYWORD),
        ("open", "The Open Modifier", Some("Allows the variable to be shadowed"), CompletionItemKind::KEYWORD),
    ])
});

/// All the general items that can appear from a normal completion action
static GENERAL_NAME_ITEMS: LazyLock<Completables> = LazyLock::new(|| {
    from_comp_items(vec![
        (
            "using", "The 'using' keyword for Max",
            Some("Use this to import a module from a library or your own modules. \
            This can also import objects and symbols from a module using member accessing (e.g. using math.cos). \
            Always end the using statement with a semicolon. It *guarantees* the server to know what you are using/ \
            The word 'using' is a real consideration as to how importing in Max works, as 'using' a module means \
            the compiler has automatic access to whatever was imported, essentially knowing what was imported in \
            *past tense*. This means the Runtime cares not about what methods or objects imported are passed into it, \
            it only cares that the imported object exists from the compiler's knowledge."),
            CompletionItemKind::KEYWORD
        ),
        (
            "decl", "Begins a variable declaration",
            Some("Declarations in Max can be verbose but straightforward, as the structure is as follows:
             - 'decl' -> [modifiers (e.g. 'fixed')] -> name -> [as type] -> = value -> [, resort otherValue]
            Although the creator of Max used PascalCase in his variable naming, there are *no* strict casing guidelines for declarations."),
            CompletionItemKind::KEYWORD
        ),
        (
            "resort", "Signifies a declaration resortable",
            Some("The keyword in a declaration that declares a variable's resort value. A resort value is a held value within a declaration \
            that is called when the variable becomes nil, and **immediately** replaces the nil with the resort value. Essentially, a declaration \
            with a resort value can **never** be nil. Resort values can *never* be changed, and also follow typing rules if specified in the declaration."),
            CompletionItemKind::KEYWORD
        ),
        ("say", "", Some("Max's built-in keyword to print out whatever follows it to the stdout"), CompletionItemKind::KEYWORD),
        (
            "def", "Begins a task definition",
            Some("Task definitions in Max are symbols in a module that vary in concept and use, but \
            always follow two core rules: They can be called in one way or another, and they hold repeatable code. \
            Task definitions are always able to imported from other modules, and are global in the module once defined."),
            CompletionItemKind::KEYWORD
        ),
        (
            "model", "Begins the definition of a model",
            Some("Model definitions, alike task definitions, are seperated into different kinds \
            and are used to create representations of other things or collections in general."),
            CompletionItemKind::KEYWORD
        ),
        (
            "enum", "Begins an enum definition",
            Some("Enums are containers that hold members that can be accessed from the container. \
            Enums are global to the entire module once defined (unless it is skipped over in runtime), and are accessible \
            from other modules. Enum members can hold sub-members or a sub-enum reference. These essentially allow members of \
            an enum to be containers themselves that hold enums deeper in the 'roots' of an enum."),
            CompletionItemKind::KEYWORD
        ),
        ("if", "A statement with a condition and branches", Some("Allows evaluating a condition and running different blocks of code depending on the condition result. \
        The condition must always result in a boolean."), CompletionItemKind::KEYWORD),
        ("then", "Starts a new block of code", Some("This is identical to 'do', but better represents statements that 'branch' out."), CompletionItemKind::KEYWORD),
        ("elif", "", Some("Adds another conditional branch to be evaluated in an if statement."), CompletionItemKind::KEYWORD),
        ("else", "", Some("Represents the start of a block of code that is defaulted to when a condition is not met."), CompletionItemKind::KEYWORD),
        ("maybe", "", Some("A specific block of code for if statements that is evaluated when the condition is a possible."), CompletionItemKind::KEYWORD),
        ("conclude", "", Some("A universal keyword that always represents the end of a block of code."), CompletionItemKind::KEYWORD),
        ("while", "Runs whilst a condition is true", Some("Allows running a block of code constantly whilst a given condition is **true**."), CompletionItemKind::KEYWORD),
        ("for", "Iterates over integer indexes", Some("Allows running a block of code a certain number of times using a starting integer and ending integer. \
        The declared integer can also be used within the block of code, and is updated every loop."), CompletionItemKind::KEYWORD),
        ("foreach", "Iterates over a collection", Some("Allows running a block of code with a given collection and variable(s) tied to the items in said collection. \
        Each item is used in the block of code invidually, and the block runs as many times as there are items in the collection."), CompletionItemKind::KEYWORD),
        ("match", "Matches an expression against patterns", Some("Evaluates an expression and matches it against cases. Once a case matches, the case block runs. \
        A match statement can also have a *default* block of code using 'else'."), CompletionItemKind::KEYWORD),
        ("case", "Holds a pattern to match against", Some("Starts a case by following up with a value to match against a match statements expression. \
        Once this case statement matches, the matching stops and runs the block of code. If there is no 'break' at the end of a case, \
        the match statements immediately ends. However, a 'fallthrough' leads through to the **next** case **automatically** and runs it's code, and so on \
        until a break statement is hit. Else cases cannot be fallen through to"), CompletionItemKind::KEYWORD),
        ("do", "Starts a new block of code", Some("This is identical to 'then', but better represents statements that loop over a block of code."), CompletionItemKind::KEYWORD),
        ("true", "A keyword representing 'true'", None, CompletionItemKind::KEYWORD),
        ("false", "A keyword representing 'false'", None, CompletionItemKind::KEYWORD),
        ("possible", "A 'third' boolean with special usage", Some("A boolean type that can have an attached condition using 'when()'. When this posssible is evaluated by the condition, \
        it becomes either true or false, and acts like either values with expressions and code interactions. \
        A possible with a condition will constantly check it's condition when some kind of expression or statement is run,
        *immediately* switching from true and false depending on the conditions newly evaluated value. You can stop a \
        possible from being evaluated by it's condition(s) by using 'freeze()'. \
        Possibles have their own unique interaction with true and false when unevaluated."), CompletionItemKind::KEYWORD),
        ("break", "", Some("Breaks out of a loop or statement if supported. This does *not* break out of tasks."), CompletionItemKind::KEYWORD),
        ("skip", "", Some("Skips over **one** iteration of a loop, moving back to the beginning of the loop block \
        and updating any values based on the loop as though one loop block was completed."), CompletionItemKind::KEYWORD),
        ("fallthrough", "", Some("Specific to match cases. Allows stopping the current case's execution to fall through to the \
        next. This errors when used in the last case, or when behind a binding pattern case."), CompletionItemKind::KEYWORD),
        ("nil", "The 'nil' value of Max", Some("Any variable of any type can be assigned nil, but it can be replaced \
        by resort values instead if you wish."), CompletionItemKind::KEYWORD),
        ("as", "Keyword used to indicate static type specification.", None, CompletionItemKind::KEYWORD),
        ("to", "Keyword used to indicate a range.", None, CompletionItemKind::KEYWORD),
        ("of", "Keyword used to indicate static element type specification in collection types.", None, CompletionItemKind::KEYWORD),
        ("in", "Keyword used to tie a variable to the individual elements of a collection being iterated over.", None, CompletionItemKind::KEYWORD),
        ("with", "Keyword used to signify a tasks parameters. This is always followed by parenthesis", None, CompletionItemKind::KEYWORD),
        ("return", "", Some("Signifies the return from a task, ending it **early**. A return statement can also carry a value with, \
        supplying a value that assigned itself to a task call."), CompletionItemKind::KEYWORD),
        ("yield", "", Some("*Specific* to coroutines, this yields the coroutine by returning, with an optional value. \
        Yielding **preserves** the position the coroutine currently is, meaning once the coroutine is run again, \
        it picks back up where it left after the yield."), CompletionItemKind::KEYWORD),
        ("emit", "Used to emit events", Some("Emits an event task that follows it. Since events are partial, the payload an event recieves (alike parameters) \
        are in *order of the definitions* of the event partials."), CompletionItemKind::KEYWORD),
        ("members", "Keyword that signifies defining the members of an enum or sub-members of an enum member.", None, CompletionItemKind::KEYWORD),
        ("not", "NOT Unary operator", Some("Inverses a given boolean value or boolean resulting from an expression. With unresolved possibles, \
        not does not affect it at all."), CompletionItemKind::OPERATOR),
        ("and", "AND logic operator", Some("Requires the left hand and right hand expressions to both \
        evaluate to true in order to become true."), CompletionItemKind::OPERATOR),
        ("or", "OR logic operator,", Some("If either the left hand or right hand expressions resolve to true, \
        the or expression resolves to true entirely"), CompletionItemKind::OPERATOR),
        ("step", "", Some("Operator keyword used in for loops to specify the incremental value the for loop variable is added by every loop. \
        A negative step means the variable will step backwards."), CompletionItemKind::OPERATOR),
        ("input", "The global input() task", None, CompletionItemKind::FUNCTION),
        ("when", "The global when() task", None, CompletionItemKind::FUNCTION),
        ("freeze", "The global freeze() task", None, CompletionItemKind::FUNCTION),
        ("error", "The global error() task", None, CompletionItemKind::FUNCTION)
    ])
});

/// Entry point for completion. See the module docs for the whole pipeline.
///
/// `pos` is an LSP position: **0-based** line, and `character` counted in **UTF-16 units**.
/// `registry` provides the members of native types and modules (`"abc".toUpper`, `math.sqrt`).
///
/// Only the `Member` and `TypeName` arms build a [`scope::Scope`], because lexing and parsing the
/// whole document is the expensive step and the other arms don't need it.
pub fn complete(doc: &Arc<Document>, pos: Position, registry: &NativeRegistry, cache: &ModuleCache, open: &HashMap<PathBuf, Arc<Document>>) -> Completables {
    let context: Context = context(line_prefix(&doc.text, pos));
    // Lazily build the scopes
    let build_scope = || -> Option<Scope> {
        let analysis = doc.analysis()?;
        let modules = cache.tables_for(&analysis.using, open);
        Some(scope_at(&analysis, modules, cursor_of(&doc.text, pos))) // LSP is 0-based, spans are 1-based, so we accommodate
    };

    match context {
        Context::None => vec![],

        Context::Member(chain) => build_scope().map_or_else(Vec::new, 
            |scope| complete_member(&chain, &scope, registry)),

        // int, float, ... plus the file's enum names
        Context::TypeName => {
            let mut total: Completables = TYPE_NAME_ITEMS.clone();
            // Extend when the scope exists
            if let Some(scope) = build_scope() {
                total.extend(named_scope_items(&scope));
            }
            total
        },
        Context::Inheritable => {
            build_scope().map_or_else(Vec::new, |scope| {
                construct_scope_items(&scope, "object")
            })
        },
        Context::Implementable => {
            build_scope().map_or_else(Vec::new, |scope| {
                construct_scope_items(&scope, "interface")
            })
        }
        // function, coroutine, event, native...
        Context::TaskKind => TASK_TYPE_NAME_ITEMS.clone(),
        // object, struct, interface, repr...
        Context::ModelKind => MODEL_TYPE_NAME_ITEMS.clone(),
        // Inside '#[...]'
        Context::Attributes => ATTRIBUTE_NAME_ITEMS.clone(),
        // After `decl` and before the variable name
        Context::DeclarationModifier(names) => DECLARATION_MODIFIER_NAME_ITEMS.iter()
            .filter(|item| names.contains(&item.label)).cloned().collect(),
        // keywords, types, global tasks, module names, symbols, yada yada...
        Context::General => {
            let mut completables = build_scope().map_or_else(Vec::new, |scope| {
                let mut symbols = symbol_items(&scope);
                symbols.extend(named_scope_items(&scope));
                symbols.extend(module_scope_items(&scope));
                symbols
            });
            completables.extend(GENERAL_NAME_ITEMS.clone());

            completables
        },
        Context::Value(v) => {
            let mut items = build_scope()
                .map_or_else(Vec::new, |scope| value_items(&v, &scope));

            // Then everything General offers, minus what we already listed (avoids duplicate suggestions)
            let extra: Completables = GENERAL_NAME_ITEMS.iter()
                .filter(|g| !items.iter().any(|i| i.label == g.label))
                .cloned().collect();
            items.extend(extra);
            items            
        }
    }
}

/// Specifically used for determining how to detail a completion item
/// for any of the members of this enum.
enum ScopeItemKind {
    Enum(Vec<EnumMember>),
    Object(ObjectLikeDefinition),
    Struct(ObjectLikeDefinition),
    Interface(InterfaceDefinition),
    Repr(ReprInformation)
}

fn named_scope_items(scope: &Scope) -> Completables {
    let items: &[Completables; 5] = &[
        construct_scope_items(scope, "enum"),
        construct_scope_items(scope, "object"),
        construct_scope_items(scope, "struct"),
        construct_scope_items(scope, "interface"),
        construct_scope_items(scope, "repr")
    ];
    let merged: Completables = items.concat();
    merged
}

fn construct_scope_items(scope: &Scope, kind: &str) -> Completables {
    match kind {
        "enum" => scope.enums.iter().map(
            |(enum_name, members)|
            documented_completion_item(enum_name, "", named_scope_item_docs(ScopeItemKind::Enum(members.clone()), Some(enum_name.clone())), CompletionItemKind::ENUM)
        ).collect(),
        "object" => scope.objects.iter().map(
            |(obj_name, obj_def)|
            documented_completion_item(obj_name, "", named_scope_item_docs(ScopeItemKind::Object(obj_def.clone()), None), CompletionItemKind::CLASS)
        ).collect(),
        "struct" => scope.structs.iter().map(
            |(struct_name, struct_def)|
            documented_completion_item(struct_name, "", named_scope_item_docs(ScopeItemKind::Struct(struct_def.clone()), None), CompletionItemKind::STRUCT)
        ).collect(),
        "interface" => scope.interfaces.iter().map(
            |(interf_name, interf_def)|
            documented_completion_item(interf_name, "", named_scope_item_docs(ScopeItemKind::Interface(interf_def.clone()), None), CompletionItemKind::INTERFACE)
        ).collect(),
        "repr" => scope.reprs.iter().map(
            |(repr_name, repr_info)|
            documented_completion_item(repr_name, "", named_scope_item_docs(ScopeItemKind::Repr(repr_info.clone()), None), CompletionItemKind::INTERFACE)
        ).collect(),

        _ => Vec::new()
    }
}

/// Creates the `documentation` for a Completion item using the given `ScopeItemKind`.\
/// Extra info can be passed into `extra`, aka the name of the ItemKind if needed.
fn named_scope_item_docs(item_kind: ScopeItemKind, extra: Option<String>) -> impl Into<String> {
    match item_kind {
        ScopeItemKind::Enum(members) => {
            let conjoin = |vec: Vec<max_compiler::ast::EnumMember>| -> Vec<String> {
                let string_vec: Vec<String> = vec.iter().map(|member| {
                    let mut member_doc = format!("\t{} = {}", &member.name, member.enumerable);
                    if let Some(reference) = &member.sub_enum_reference {
                        member_doc.push_str(&format!(" $ {},", reference));
                    } else if let count = member.sub_members.len() && count > 0 {
                        member_doc.push_str(&format!(" $ members /// {} sub-members \\\\\\ conclude,", count));
                    }
                    // Little final touch!
                    if member_doc.find(',').is_none() {
                        member_doc.push(',');
                    }
                    member_doc
                }).collect();
                string_vec
            };

            // To preserve the tab spaces, we use ```...```
            // Add members and touch with 'conclude'!
            let strung: String = format!("```max\nenum {} members\n{}\nconclude\n```", extra.unwrap_or_default(), conjoin(members).join("\n"));
            strung
        }

        ScopeItemKind::Object(object) => {
            object_like_item_doc(&object)
        }
        ScopeItemKind::Struct(r#struct) => {
            object_like_item_doc(&r#struct)
        }

        ScopeItemKind::Interface(interface) => {
            let interf_name = &interface.name.node;
            let (mut field_contracts, mut task_contracts) = (Vec::new(), Vec::new());
            interface.members.iter().for_each(|memb| {
                match memb {
                    max_compiler::ast::InterfaceMember::Field(f) => {
                        let name = &f.name.node;
                        let r#type = f.type_ref.node.to_max_name();
                        
                        let full = format!("\tdecl{} {} as {};", f.modifiers.max_representation(), name, r#type);
                        field_contracts.push(full);
                    }

                    max_compiler::ast::InterfaceMember::Task(t) => {
                        let name = &t.name.node;
                        let task_type = &t.task_type;

                        let mut params: Vec<String> = Vec::new();
                        for param in &t.params {
                            let p_name = &param.name.node;
                            let p_type = param.type_ref.clone().map_or(String::new(),
                                |t| format!(" as {}", t.node.to_max_name())
                            );
                            
                            let full_param = format!("{p_name}{p_type}");
                            params.push(full_param);
                        }
                        let params = if !params.is_empty() {
                            format!(" with ({})", params.join(", "))
                        } else { String::new() };

                        let return_type = if let Some(r_type) = &t.return_type {
                            format!(" return {}", r_type.node.to_max_name())
                        } else { String::new() };

                        let full = format!("\tdef {task_type} {name}{params}{return_type};");

                        task_contracts.push(full);
                    }
                }
            });

            let strung: String = format!("```max\nmodel interface {interf_name} => members\n{}\n{}\nconclude\n```", field_contracts.join("\n"), task_contracts.join("\n"));
            strung
        }

        ScopeItemKind::Repr(repr) => {
            // Wowie so simplee
            let principal_type = &repr.principal_type.node;
            let formatted = format!("```max\nmodel repr {} => {};\n```", repr.name.node, principal_type.to_max_name());
            formatted
        }
    }
}

/// For `named_scope_item_docs()`; Specifically the `ScopeItemKind::Object` and `ScopeItemKind::Struct`
fn object_like_item_doc(object_like: &ObjectLikeDefinition) -> String {
    let model_name = object_like.name.node.clone();
    let model_type = if object_like.is_struct { "struct" } else { "object" };
    let param_info: Vec<String> = object_like.parameters.iter().map(|param| {
        let mut param_type = param.type_ref.clone().map_or(String::new(),
            |ty| ty.node.to_max_name()
        );
        use max_compiler::ast::ParameterKind;
        let param_kind = match param.kind {
            ParameterKind::Required => "",
            ParameterKind::Optional => "?",
            ParameterKind::Variadic => "..."
        };
        // Push the kind into the type name (e.g. "string...", "int?")
        param_type.push_str(param_kind);
        // Only the type, the name doesn't matter at this level of abstraction
        param_type.clone()
    }).collect();

    let params_joined = if param_info.is_empty() { "=>" }
    else { &format!("with ({})", param_info.join(", "))};
    let beginning = format!("model {} {} {} members", model_type, model_name, params_joined);
    
    let (mut fields, mut tasks): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    object_like.members.iter().for_each(|mem| {
            use max_compiler::ast::ModelMember;
            match mem {
                ModelMember::Field(f) => {
                    let type_name = if let Some(ty) = &f.declaration.type_ref {
                        Some(String::from(" as ") + &ty.node.to_max_name())
                    } else { None };
                    fields.push(format!(
                        "{}\tdecl {}{}",
                        f.attributes.max_representation(false), &f.declaration.name.node, type_name.unwrap_or(String::new()))
                    )
                }

                ModelMember::Task(t) => {
                    let task_type = &t.definition.kind;
                    let return_type = if let Some(ty) = &t.definition.return_type {
                        Some(String::from(" return ") + &ty.node.to_max_name())
                    } else { None };
                    // We don't need '=>' if leads to just a semicolon
                    let params = if t.definition.parameters.is_empty() { "" } else { " with (...)" };
                    tasks.push(format!(
                        "{}\tdef {} {}{}{};",
                        t.attributes.max_representation(false), &t.definition.name.node, task_type, params, return_type.unwrap_or(String::new()))
                    );
                }
            }
        }
    );

    // Two newlines to prevent cluttering
    let body = format!("{}\n\n{}", fields.join("\n\n"), tasks.join("\n\n"));

    // Our FINAL return!!! Phew
    let doc = format!("```max\n{}\n{}\nconclude\n```", beginning, body);
    doc
}

fn module_scope_items(scope: &Scope) -> Completables {
    let items =
        scope.modules.keys().map(|module| create_completion_item(module, "", CompletionItemKind::MODULE));
    items.collect()
}

/// What a value position expects, once the target's type is known
enum Wanted { Enum(String), Boolean, Other }

/// Gets the `Wanted` item kind from a target and the given scope.
/// Both `ValueTarget::Declared` and `ValueTarget::Variable` result in the same final process
/// of matching what the **`MemberTy`** or declared **type name** wants,
/// but undergo the process differently.
fn wanted_type(target: &ValueTarget, scope: &Scope) -> Wanted {
    match target {
        ValueTarget::Declared(name) => match name.as_str() {
            "boolean" => Wanted::Boolean,

            n if scope.enums.contains_key(n) => Wanted::Enum(n.to_owned()),

            _ => Wanted::Other,
        },

        // Notice this arm to simply be ValueTarget::Declared but first using a lookup in the scope symbols
        ValueTarget::Variable(name) => {
            // Latest declaration wins, so shadowing works!
            let Some(sym) = scope.symbols.iter().rev().find(|s| &s.name == name)
                else { return Wanted::Other };
            
            match (&sym.decl_ty, &sym.ty) {
                (MemberTy::Enum(e), _) => Wanted::Enum(e.clone()),

                (MemberTy::Key("BooleanType"), _) => Wanted::Boolean,
                
                // No annotation, but initialised with an enum member: assume it stays in that enum
                (MemberTy::Unknown, MemberTy::EnumMember(path)) => Wanted::Enum(path[0].clone()),
                _ => Wanted::Other,
            }
        }
    }
}

fn cursor_of(text: &str, pos: Position) -> (u32, u32) {
    // Grab the line
    let line = text.lines().nth(pos.line as usize).unwrap_or_default();
    let (mut units, mut chars) = (0u32, 0u32);
    // Count each character by it's UTF-16 length until we reach the cursor character
    for c in line.chars() {
        if units >= pos.character { break; }
        units += c.len_utf16() as u32;
        // The actual chars length continues only to grow by 1
        chars += 1;
    }
    (pos.line + 1, chars + 1)
}

// ------------------------------ \\
// ----- COMPLETION HELPERS ----- \\
// ------------------------------ \\

/// Gets the `CompletionItem`s suitable for the `ValueTarget` and scope. This supplies the
/// items needed, whilst [`wanted_type`] is what actually gets the `Wanted` item kinds.
/// 
/// ## Supported
/// Currently supports the kinds in `Wanted`, with `Wanted::Other` not suggesting anything.
/// 
/// Value `CompletionItem`s are then given a `sort_text` of **`Some(0...)`**, where the '0'
/// tells VS Code to put the item above all others.
fn value_items(target: &ValueTarget, scope: &Scope) -> Completables {
    let mut items: Completables = match wanted_type(target, scope) {
        Wanted::Boolean => ["true", "false", "possible"].iter()
            .map(|v| create_completion_item(*v, "boolean value", CompletionItemKind::KEYWORD))
            .collect(),

        Wanted::Enum(name) => scope.enums.get(&name).map(|members| {
            members.iter().map(|m| create_completion_item(
                // inserts the full `Item.Tool`, surely that's nicer?
                format!("{name}.{}", m.name),
                format!("member of {name}"),
                CompletionItemKind::ENUM_MEMBER,
            )).collect()
        }).unwrap_or_default(),

        Wanted::Other => vec![],
    };

    // Fun Fact: VS Code orders by `sort_text`; the leading "0" floats these above the keyword list
    for item in &mut items {
        item.sort_text = Some(format!("0{}", item.label));
    }
    items
}

/// Creates a list of `CompletionItem`s from the given scope's `Symbol`s
fn symbol_items(scope: &Scope) -> Completables {
    let mut seen = HashSet::new();
    scope.symbols.iter().filter(
        |sym| seen.insert(sym.name.clone())
    ).map(
        |s| CompletionItem {
            label: s.name.clone(),
            kind: Some(CompletionItemKind::VARIABLE),
            detail: Some(format!("Typing: {}", symbol_ty(s))),
            documentation: if let Some(m) = s.modifiers {
                Some(Documentation::MarkupContent(MarkupContent {
                    kind: tower_lsp::lsp_types::MarkupKind::Markdown,
                    value: format!(
                        "{}",
                        format!("**Modifiers**:{}", m.document())
                    )
                }))
            } else {
                None
            },
            sort_text: Some(format!("1{}", s.name)),
            ..Default::default()
        }
    ).collect()
}

/// Simply gets the appropriate type name for a given `Symbol`
fn symbol_ty(symbol: &Symbol) -> String {
    if !matches!(symbol.decl_ty, MemberTy::Unknown) {
        ty_name(&symbol.decl_ty)
    } else {
        ty_name(&symbol.ty)
    }
}

/// Converts a `MemberTy` to a formatted string for display
fn ty_name(ty: &MemberTy) -> String {
    match ty {
        MemberTy::Unknown => String::from("dynamic"),
        MemberTy::Key(name) => key_name(name).to_owned(),
        MemberTy::Module(module) => String::from("module-") + module,

        MemberTy::Enum(enum_name) => format!("(Enum) {}", enum_name),
        MemberTy::EnumMember(member_name) => {
            let pathing = member_name.join(" -> ");
            format!("(Sub-Member) {}", pathing)
        }

        MemberTy::Object(object_name) => format!("(Object) {}", object_name),
        MemberTy::Struct(struct_name) => format!("(Struct) {}", struct_name),
    }
}

/// Returns the Max appropriate name for n from a
/// `MemberTy::Key(n)`. Returns *dynamic* by default.
fn key_name<'a>(name: &'a str) -> &'a str {
    match name {
        "IntegerType" => "int",
        "FloatType" => "float",
        "StringType" => "string",
        "BooleanType" => "boolean",
        "CoroutineType" => "coroutine",
        "ListType" => "list",
        "DictionaryType" => "dictionary",

        _ => "dynamic"
    }
}