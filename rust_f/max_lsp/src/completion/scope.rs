use std::collections::HashMap;

use max_compiler::lexer::Lexer;
use max_compiler::parser::Parser;
use max_compiler::ast::{Declaration, EnumMember, Expression, ExpressionKind, ModelDefinition, ModifierSet, ObjectLikeDefinition, StatementKind, TypeRef};
use max_compiler::token::{Token, TokenKind as K};

#[derive(Clone)]
pub enum MemberTy {
    Key(&'static str),
    Enum(String),
    /// Holds a specific member known from it's path, denoted by the vector of strings that join to form said path
    EnumMember(Vec<String>),
    Object(String),
    Struct(String),
    Unknown,
}

/// Holds the same *line/column* convention as the public `Span`, but as a type
type Pos = (u32, u32);

/// A name that is visible at the cursor, with its guessed type. Variables only for now;
/// parameters will join them soon!
#[derive(Clone)]
pub struct Symbol {
    pub name: String,
    /// The best guess to what the symbol holds *now*
    pub ty: MemberTy,
    /// What the user wrote after `as`
    pub decl_ty: MemberTy,
    /// When `None`, this won't even be written in the details
    pub modifiers: Option<ModifierSet>
}

#[derive(Clone, PartialEq)]
enum FrameKind {
    Branch,
    Match,
    Case,
    Loop,
    Task,
    Block,
    Members
}

#[derive(Clone)]
struct Frame { kind: FrameKind, symbols: Vec<Symbol>, deferred: bool }   // deferred = a task body

impl Frame {
    pub fn new(kind: FrameKind, deferred: bool) -> Self {
        Frame { kind, symbols: Vec::new(), deferred }
    }
}

/// An opener seen (`while`, `define`, `match`...) but whose `do`/`then` hasn't arrived yet.
/// It carries the names that will be visible inside the block (parameters, loop variables).
/// 
/// The deferred represents whether the incomplete body can access variables that may have
/// already dropped (such as Tasks).
struct Pending { kind: FrameKind, symbols: Vec<Symbol>, deferred: bool }

impl Pending {
    pub fn new(kind: FrameKind) -> Self {
        Pending { kind, symbols: Vec::new(), deferred: false }
    }

    pub fn into_frame(self) -> Frame {
        Frame {
            kind: self.kind,
            symbols: self.symbols,
            deferred: self.deferred
        }
    }
}

/// Gets the symbols from a given slice of `Token`s, cursor position, and `ScopeLocals`.
/// This creates a stack of `Frame`s. Each frame holds it's kind, and is used to
/// maintain the order of `Pending`.
/// 
/// There can only be one `Pending`, and multiple bodies missing an ending conclude will
/// resolve to the *inner-most* body, essentially collecting the symbols of all the passed-by
/// bodies.
/// 
/// **ALL** declarations at root after the cursor are also collected, since tasks can rely
/// on these declarations despite being defined before them.
/// 
///  -- **CURRENT LIMITATIONS** --
/// - Expression lambdas (`(x) => x + 1`) do not scope their parameters yet as they do
/// not rely on body keywords like `do` or `conclude`
/// - Object-Construction parameters end up visible in object methods
pub fn symbols_at(tokens: &[Token], cursor: Pos, locals: ScopeLocals) -> Vec<Symbol> {
    // Our beginning stack
    let mut stack = vec![Frame::new(FrameKind::Block, false)];
    let mut pending: Option<Pending> = None;
    // The stack as it was at the cursor
    let mut snapshot: Option<Vec<Frame>> = None;
    // Root declarations AFTER the cursor
    let mut late_root: Vec<Symbol> = Vec::new();
    let mut i = 0;

    while i < tokens.len() {
        if snapshot.is_none() && tokens[i].span.start_pos() >= cursor { snapshot = Some(stack.clone()); }

        // `flag.then(..)`, `x.members`: a keyword after a dot is a member name, not structure
        if i > 0 && tokens[i - 1].kind == K::Dot { i += 1; continue; }

        match tokens[i].kind {
            K::IfBegin => pending = Some(Pending::new(FrameKind::Branch)),
            K::Match => pending = Some(Pending::new(FrameKind::Match)),
            K::Elif => { pop_if(&mut stack, &[FrameKind::Branch]); pending = Some(Pending::new(FrameKind::Branch)); }
            K::Maybe => { pop_if(&mut stack, &[FrameKind::Branch]); stack.push(Frame::new(FrameKind::Branch, false)); }
            K::Else => {
                // `else` ends an if-branch, or the last case of a match. But either way it opens a replacement block
                let replaced = if top_is(&stack, FrameKind::Case) { FrameKind::Case } else { FrameKind::Branch };
                pop_if(&mut stack, &[FrameKind::Branch, FrameKind::Case]);
                stack.push(Frame::new(replaced, false));
            }
            K::Case => { pop_if(&mut stack, &[FrameKind::Case]); pending = Some(Pending::new(FrameKind::Case)); }
            K::While => pending = Some(Pending::new(FrameKind::Loop)),
            K::For | K::Foreach => pending = Some(loop_with_variables(tokens, i).unwrap_or(Pending::new(FrameKind::Loop))),
            K::Def => pending = Some(task_with_parameters(tokens, i, locals)),

            K::Then => stack.push(pending.take().unwrap_or(Pending::new(FrameKind::Branch)).into_frame()),
            // `=> do` lambdas land here
            K::Do => stack.push(pending.take().unwrap_or(Pending::new(FrameKind::Block)).into_frame()),
            K::Members => stack.push(Frame::new(FrameKind::Members, false)),

            K::ConcludeStatement if stack.len() > 1 => {
                // NOTE: A match is closed by ONE conclude, after its last case body
                if stack.pop().is_some_and(|f| f.kind == FrameKind::Case) {
                    pop_if(&mut stack, &[FrameKind::Match]);
                }
            }

            K::Decl => {
                if let Some((decl, used)) = parse_declaration_at(tokens, i) {
                    let finished_before_cursor = decl.full_span.end_pos() < cursor;
                    if snapshot.is_none() && finished_before_cursor {
                        let symbol = symbol_from(&decl, &stack, locals);
                        stack.last_mut().unwrap().symbols.push(symbol);
                        // Skip tokens the declaration already consumed
                        i += used; continue;
                    }
                    // Aka a declaration at the root
                    if snapshot.is_some() && stack.len() == 1 {
                        late_root.push(symbol_from(&decl, &stack, locals));
                    }
                    // A declaration the cursor is INSIDE (`declare f = (x) => do |`) is not skipped, so its block opens
                }
            }

            _ => {}
        }
        i += 1;
    }

    let snapshot = snapshot.unwrap_or(stack);       // cursor was at the very end
    let in_task = snapshot.iter().any(|f| f.deferred);
    let mut symbols: Vec<Symbol> = snapshot.into_iter().flat_map(|f| f.symbols).collect();   // outermost first
    if in_task { symbols.splice(..0, late_root); }  // task bodies run later, so later root variables count
    symbols
}

/// Pops the stack if the last `Frame` in the stack is one of the given `FrameKind`s
fn pop_if(stack: &mut Vec<Frame>, kinds: &[FrameKind]) {
    if stack.len() > 1 && kinds.contains(&stack.last().unwrap().kind) { stack.pop(); }
}

/// Creates a symbol using the given `Token`'s value.
/// The types are ignored, and for this reason, this
/// should be called to create variable symbols.
fn variable_symbol(token: &Token) -> Symbol {
    Symbol { name: token.value.clone(), ty: MemberTy::Unknown, decl_ty: MemberTy::Unknown, modifiers: None }
}

/// Get an `Option<Pending>` from a for loop or foreach loop, where the
/// starting symbols are the declared variables
fn loop_with_variables(tokens: &[Token], index: usize) -> Option<Pending> {
    let starter = tokens.get(index)?;
    let mut symbols = Vec::new();
    match starter.kind {
        K::For => symbols.push(variable_symbol(tokens.get(index + 1).filter(|t| t.kind == K::Identifier)?)),
        K::Foreach => {
            for token in &tokens[index + 1..] {
                // Stop at `in` / `do`, or if the header is unfinished and we've left the line
                if matches!(token.kind, K::In | K::Do) || token.span.start_line != starter.span.start_line { break; }
                // Filter out only identifiers
                if token.kind == K::Identifier { symbols.push(variable_symbol(token)); }
            }
        }
        _ => return None,
    }
    Some(Pending { kind: FrameKind::Loop, symbols, deferred: false })
}

fn task_with_parameters(tokens: &[Token], index: usize, locals: ScopeLocals) -> Pending {
    // The header ends at `do`, or at the next definition if the user hasn't typed `do` yet
    let end = index + 1 + tokens[index + 1..].iter().take_while(|t| !matches!(t.kind, K::Do | K::Def)).count();
    let mut symbols = Vec::new();

    if let Some(with) = tokens[index..end].iter().position(|t| t.kind == K::With) {
        // The parser reads `(a as int, b, ...)` and stops at the `)`. Which is like... Common sense, no?
        if let Ok(params) = Parser::new(tokens[index + with + 1..end].to_vec()).parse_parameters() {
            for p in params {
                let ty = p.type_ref.as_ref().map_or(MemberTy::Unknown, |t| ty_from_ref(&t.node, locals));
                symbols.push(Symbol { name: p.name.node, ty: ty.clone(), decl_ty: ty, modifiers: None });
            }
        }
    }
    Pending { kind: FrameKind::Task, symbols, deferred: true }
}

/// Return if the top item in the stack's kind matches the given
fn top_is(stack: &[Frame], kind: FrameKind) -> bool {
    stack.last().is_some_and(|f| f.kind == kind)
}

/// From the declaration, stack and locals, infer and create a `Symbol`
/// from the info.
fn symbol_from(decl: &Declaration, stack: &[Frame], locals: ScopeLocals) -> Symbol {
    let known: Vec<Symbol> = stack.iter().flat_map(|f| f.symbols.iter().cloned()).collect();
    let inferred = infer(&decl.value, &known, locals);
    let declared = decl.type_ref.as_ref().map_or(MemberTy::Unknown, |r| ty_from_ref(&r.node, locals));
    let ty = match (&declared, inferred) {
        (_, t @ MemberTy::EnumMember(_)) => t,
        (MemberTy::Unknown, inferred) => inferred,
        (declared, _) => declared.clone(),
    };
    let modifiers = Some(decl.modifiers);
    Symbol { name: decl.name.clone(), ty, decl_ty: declared, modifiers }
}

/// Runs the real parser on the tokens from `index`; returns the declaration and how many tokens it used
fn parse_declaration_at(tokens: &[Token], index: usize) -> Option<(Declaration, usize)> {
    let mut parser = Parser::new(tokens[index..].to_vec());
    let declaration = parser.parse_declaration().ok()?;
    Some((declaration, parser.position()))
}

/// Represents a map of enums/enum members and their respective (sub-)members
pub type EnumMembs = HashMap<String, Vec<EnumMember>>;
/// A map of model names and their definitions
pub type ObjectLikes = HashMap<String, ObjectLikeDefinition>;
// A map of task names and their definitions, *regardless* of their task-type
// pub type TaskCallables = HashMap<String, TaskDefinition>;

/// Combines the local fields of a `Scope` into one to prevent parameter
/// overcrowding in functions. The first `ObjectLikes` is for objects, whilst
/// the second is for structs
pub type ScopeLocals<'a> = (&'a EnumMembs, &'a ObjectLikes, &'a ObjectLikes);

/// What the document defines that completion can see.
/// Do not confuse this as scopes for variable declaration!
///
/// `symbols` are **position-dependent**: meaning only declarations *before* the cursor line are included.
/// `enums` are **not** position-dependent, because the compiler hoists all enum definitions, so
/// an enum written below the cursor is still usable above it.
/// A scope held within a file
pub struct Scope {
    /// Variables and parameters, in source order
    pub symbols: Vec<Symbol>,
    /// This file's enums
    pub enums: EnumMembs,
    pub objects: ObjectLikes,
    /// The structs are seperated from objects to make finding specifics easier
    pub structs: ObjectLikes
}

/// A written type annotation (`as string`) to a [`MemberTy`]. Static typing means the
/// declared type is forced to be known to without checking it against the value.
pub fn ty_from_ref(t: &TypeRef, locals: ScopeLocals) -> MemberTy {
    match t {
        TypeRef::Int => MemberTy::Key("IntegerType"),
        TypeRef::Float => MemberTy::Key("FloatType"),
        TypeRef::Str => MemberTy::Key("StringType"),
        TypeRef::Boolean => MemberTy::Key("BooleanType"),
        TypeRef::Coroutine => MemberTy::Key("CoroutineType"),
        TypeRef::List(_) => MemberTy::Key("ListType"),
        TypeRef::Dictionary(..) => MemberTy::Key("DictionaryType"),
        TypeRef::Named(name) => if locals.0.contains_key(name) {
            MemberTy::Enum(name.clone())
        } else if locals.1.contains_key(name) { 
            MemberTy::Object(name.clone())
        } else if locals.2.contains_key(name) {
            MemberTy::Struct(name.clone())
        } else { MemberTy::Unknown }
    }
}

/// Guesses the type of an expression, for declarations with no `as`
/// (`decl count = 4` means `IntegerType`).
/// 
/// The function intakes an `Expression` whose kind will be matched against,
/// the known `Symbol`s within the scope so far, and a map of all enums
/// within the `Scope`; Recall that enums are global in a file.
///
/// It follows the same rules as the VM's arithmetic: a string on either side of `+` gives a
/// string, an int mixed with a float gives a float, comparisons and `and`/`or` give booleans, and
/// a plain variable takes on that variable's type (searched backwards so shadowing works)... And so on.
/// Calls, indexing and anything else are `Unknown`.
fn infer(expr: &Expression, known: &[Symbol], locals: ScopeLocals) -> MemberTy {
    match &expr.kind {
        ExpressionKind::Integer(_) => MemberTy::Key("IntegerType"),
        ExpressionKind::Float(_) => MemberTy::Key("FloatType"),
        ExpressionKind::Str(_) => MemberTy::Key("StringType"),
        ExpressionKind::Boolean(_) => MemberTy::Key("BooleanType"),
        ExpressionKind::List(_) => MemberTy::Key("ListType"),
        ExpressionKind::Dictionary(_) => MemberTy::Key("DictionaryType"),

        // `declare b = a` takes a's type, as simple as pi!
        ExpressionKind::Variable(name) => {
            // A match statement does not really work in this scenario
            if let Some(found_var) = known.iter().rev().find(|s| &s.name == name) {
                found_var.ty.clone()
            }
            else if let Some((enum_name, _)) = locals.0.iter().find(|(e, _)| *e == name) {
                MemberTy::Enum(enum_name.clone())
            }
            else {
                MemberTy::Unknown
            }
        },

        ExpressionKind::Callable { callee, .. } => {
            match &callee.kind {
                ExpressionKind::MemberAccess { .. } => infer(callee, known, locals),
                ExpressionKind::Variable(name) => {
                    // Check for 'em objects and structs
                    if let Some((obj_name, _)) = locals.1.iter().find(|(o, _)| *o == name) {
                        MemberTy::Object(obj_name.clone())
                    }
                    else if let Some((struct_name, _)) = locals.2.iter().find(|(o, _)| *o == name) {
                        MemberTy::Struct(struct_name.clone())
                    }
                    // Why not the tasks join the fray?
                    else { MemberTy::Unknown }
                }

                _ => MemberTy::Unknown
            }
        }

        ExpressionKind::Comparison { .. } | ExpressionKind::Logical { .. } => MemberTy::Key("BooleanType"),

        ExpressionKind::Binary { left, right, .. } => match (infer(left, known, locals), infer(right, known, locals)) {
            (MemberTy::Key("StringType"), _) | (_, MemberTy::Key("StringType")) => MemberTy::Key("StringType"),

            (MemberTy::Key("FloatType"), MemberTy::Key("IntegerType" | "FloatType"))

            | (MemberTy::Key("IntegerType"), MemberTy::Key("FloatType")) => MemberTy::Key("FloatType"),

            (MemberTy::Key("IntegerType"), MemberTy::Key("IntegerType")) => MemberTy::Key("IntegerType"),
            _ => MemberTy::Unknown,
        },

        ExpressionKind::MemberAccess { .. } => {
            // Get the chain or get out!
            let Some(chain) = flatten_chain(expr) else { return MemberTy::Unknown; };

            // Declared vars always come first!
            let mut path = match known.iter().rev().find(|s| s.name == chain[0]) {
                Some(Symbol {
                    // Enum member? Nice!
                    ty: MemberTy::EnumMember(p), ..
                }) => p.clone(),
                Some(Symbol {
                    ty: MemberTy::Object(o), ..
                }) => vec![o.clone()],

                // Anything else => IDK!
                Some(_) => return MemberTy::Unknown,

                None => vec![chain[0].clone()]
            };
            // Always extend the rest in
            path.extend(chain[1..].iter().cloned());

            // It's *atleast* one member accessing, and enum children were found from the path
            if path.len() >= 2 && enum_children(&locals.0, &path).is_some() {
                MemberTy::EnumMember(path)
            } else {
                // What else
                MemberTy::Unknown
            }
        }

        _ => MemberTy::Unknown,
    }
}

/// The members reachable after `path`, e.g. `["Item", "Tool"]` gives Tool's sub-members.
/// `None` if any segment doesn't exist. `Some(empty)` means a real member with no children.
pub fn enum_children<'a>(enums: &'a EnumMembs, path: &[String]) -> Option<&'a [EnumMember]> {
    let mut members = enums.get(path.first()?)?.as_slice();
    for segment in &path[1..] {
        let member = members.iter().find(|m| &m.name == segment)?;
        members = match &member.sub_enum_reference {
            Some(reference) => enums.get(reference)?.as_slice(),
            // No sub-reference = look for sub-members
            None => member.sub_members.as_slice(),
        };
    }
    Some(members)
}

/// Flattens a given Expression of Member accessing into a vector of strings. A single variable
/// expression always results in a Vector of one item.
/// ### Visualisation
/// `a.b.c` as `["a", "b", "c"]`; `None` if the expression is anything other than names and dots
/// 
/// `d` as `["d"]`; `d` is a variable and considered a chain of length one
fn flatten_chain(expr: &Expression) -> Option<Vec<String>> {
    match &expr.kind {
        ExpressionKind::Variable(name) => Some(vec![name.clone()]),
        
        ExpressionKind::MemberAccess { target, member } => {
            let mut chain = flatten_chain(target)?;
            chain.push(member.clone());
            Some(chain)
        }

        _ => None,
    }
}

/// Builds the [`Scope`] for a document, using a [`Lexer`] to provide the statements to collect.
///
/// `cursor_line` is **1-based**, to match the spans in the AST; callers convert from LSP's
/// 0-based lines with `+ 1`.
///
/// It lexes and parses the whole document on every call. The parser's error recovery returns
/// whatever statements it managed to read, so a half-typed line costs only itself. But a
/// **lexer** error (unterminated string or block comment) gives an empty scope, because
/// tokenising currently stops at the first error.
/// 
/// Self Note: *Caching by document version is the obvious
/// optimisation if this ever feels slow.*
pub fn build(text: &str, cursor: Pos) -> Scope {
    let mut scope = Scope { symbols: Vec::new(), enums: HashMap::new(), objects: HashMap::new(), structs: HashMap::new() };

    // A lexer error anywhere (unterminated string/comment) means no scope for now
    let Ok(tokens) = Lexer::new(text).tokenise() else { return scope };
    let (statements, _) = Parser::new(tokens.clone()).parse();

    for s in &statements {
        match &s.kind {
            StatementKind::Enum(e) => { scope.enums.insert(e.identifier.clone(), e.members.clone()); }
            StatementKind::Model(m) => {
                match m {
                    ModelDefinition::ObjectLike(obj) => {
                        if obj.is_struct {
                            scope.structs.insert(obj.name.node.clone(), obj.clone());
                        } else {
                            scope.objects.insert(obj.name.node.clone(), obj.clone());
                        }
                    }
                }
            }

            _ => {}
        }
    }
    scope.symbols = symbols_at(&tokens, cursor, (&scope.enums, &scope.objects, &scope.structs));
    scope
}