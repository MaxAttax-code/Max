use std::{collections::HashMap, fmt, sync::Arc};

/// An enum of every OpCode
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Constant(ConstValue),
    MakeList(u32),
    MakeDictionary(u32),
    MakeTuple(u32),
    CreateCoroutine(CoroutineInfo),
    DefineEnum(EnumStructure),
    Lambda(Arc<LambdaOperand>),
    MemberAccess(MemberAccessOperand),

    DefineObject(ObjectLikeStructure),
    Construct(ConstructOperand),
    SuperConstruct(ConstructOperand),
    /// Merges the completed parent construction's fields into the active child construction.
    MergeSuperFields,
    /// Simply notifies that construction has finished
    FinishConstruct,

    Permute(Vec<usize>),

    Store(StoreOperand),
    TemporaryStore(u64),
    /// `TemporaryStore`, but also inserts into the VMs `temporary_declared_types` using
    /// a given variable name to access it's entry
    TemporaryStoreMatch(u64, Option<String>),
    Update(UpdateOperand),
    Load(String),
    TemporaryLoad(u64),
    ForeachNext(ForeachOperand),
    EnterScope,
    ExitScope,

    Throw(String),

    Add,
    Subtract,
    Multiply,
    Divide,
    Modulus,

    Compare(CompareOp),
    Index,
    UpdateIndex(UpdateIndexOperand),
    /// Specified for Match statements, with different match kinds
    Match(MatchKind),

    Call(TaskCallOperand),
    CallNative(TaskCallOperand),
    /// Specified for native module tasks
    CallNativeForward(TaskCallOperand),
    CallSuper(SuperCallOperand),
    Return,
    ReturnValue,
    Yield,
    Pop,

    Not,
    Negate,

    And,
    Or,

    Jump(usize),
    JumpIfFalse(usize),
    JumpIfPossible(usize),

    Say,
}

/*
    ----- FLAG TYPES -----
*/

// It's easier to make these options as enums rather than string choices

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp { Equal, NotEqual, Lesser, LesserEqual, Greater, GreaterEqual }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOperation { Assign, Add, Subtract, Multiply, Divide, Modulus }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberAccessType { Module, Enum, EnumMember, StaticObject, None }

/// A struct rather than an enum, as multiple modifiers may be active at onces
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers { pub open: bool, pub monic: bool, pub fixed: bool }

impl Modifiers {
    pub fn e_new() -> Self { Modifiers { open: false, monic: false, fixed: false } }

    /// Returns modifiers unique to `self`, then modifiers unique to `other`.
    /// This is returned as two strings, with fancy form:\
    /// (Assuming there are three modifiers unique)\
    /// `<modifier1>, <modifier2> or <modifier3>`
    pub fn contrasting(&self, other: &Modifiers) -> (String, String) {
        // You would not believe how complex this was
        // Just a WHOLE TON of string pushing. But this is way smarter now!
        let modifiers = [
            ("fixed", self.fixed, other.fixed),
            ("monic", self.monic, other.monic),
            ("open", self.open, other.open),
        ];
        // Format each item into a list, but the last one ends with " or <modifier>"
        let format_list = |items: Vec<&str>| match items.as_slice() {
            [] => String::new(),
            [only] => (*only).to_owned(),
            _ => format!("{} or {}", items[..items.len() - 1].join(", "), items.last().unwrap()),
        };

        // Now we filter em out!
        let only_self = modifiers.iter()
            .filter_map(|(name, this, that)| (*this && !*that).then_some(*name))
            .collect();
        let only_other = modifiers.iter()
            .filter_map(|(name, this, that)| (*that && !*this).then_some(*name))
            .collect();

        (format_list(only_self), format_list(only_other))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConstValue {
    Integer(i64),
    Float(f64),
    Str(String),
    Boolean(bool),
    Possible,
    Nil,
    List(Vec<ConstValue>),
    Dictionary(Vec<(ConstValue, ConstValue)>),
    Tuple(Vec<ConstValue>),
}


// -------------------- \\
// -- TYPES & VALUES -- \\
// -------------------- \\

/*
    ----------------------
    ----- TYPE NAMES -----
    ----------------------
*/

/// An enum of all possible `MaxType`
#[derive(Debug, Clone, PartialEq)]
pub enum MaxType {
    NumberType,
    IntegerType,
    FloatType,

    StringType,

    BooleanType,
    PossibleType,

    ListType(Option<Box<MaxType>>),
    DictionaryType(Option<Box<MaxType>>, Option<Box<MaxType>>),
    TupleType(Vec<MaxType>),

    TaskType(usize), // I.e. Lambdas
    // All models can be types
    ObjectType(String),
    CoroutineType,

    EnumType(String), // An EnumType has a specific identifier unique to it

    // A special type for niche situations within the code
    NoType
}

impl MaxType {
    /**
        Returns true if the `actual` type can be assigned to a variable expecting `self
        ### Example
        IntegerTypes are assignable to FloatTypes

        ```
        # use max_bytecode::MaxType;
        let integerType = MaxType::IntegerType;

        println!("{}", integerType.is_assignable_to(MaxType::FloatType)) // Prints true
        ```
    */
    pub fn is_assignable_to(&self, actual: &MaxType) -> bool {
        // When we are just comparing a type to itself
        if self == actual {
            return true;
        }

        match (self, actual) {
            // NumberType accepts both IntegerType and FloatType
            (MaxType::NumberType, MaxType::IntegerType) => true,
            (MaxType::NumberType, MaxType::FloatType) => true,

            // A FloatType can accept an IntegerType (but not vice versa)
            (MaxType::FloatType, MaxType::IntegerType) => true,

            // A possible type is also a Boolean-Like
            (MaxType::BooleanType, MaxType::PossibleType) => true,
            
            // Nested type checking for lists (E.g. A list of numbers are both ints and floats; This prevents weird type errors)
            (MaxType::ListType(Some(expected_elem)), MaxType::ListType(Some(actual_elem))) => {
                expected_elem.is_assignable_to(actual_elem)
            }

            // By default!
            (MaxType::ListType(None), MaxType::ListType(_)) => true,

            (MaxType::DictionaryType(Some(expected_key), Some(expected_val)), MaxType::DictionaryType(Some(actual_key), Some(actual_val))) => {
                expected_key.is_assignable_to(actual_key) && expected_val.is_assignable_to(actual_val)
            }
            
            _ => false,
        }
    }

    /// Checks if a given type is valid to be a dictionary key
    pub fn valid_dictkey_type(&self, value: &MaxType) -> bool {
        match self {
            // Pretty cool, '..' means just ignore what's inside
            MaxType::DictionaryType( .. ) => {
                if matches!(value, MaxType::StringType | MaxType::IntegerType) {
                    return true
                }

                false
            }

            _ => { println!("Can only call this function on dictionaries!"); false }
        }
    }
}

impl fmt::Display for MaxType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Write out the name of the Type
        match self {
            MaxType::NumberType => write!(f, "NumberType"),
            MaxType::IntegerType => write!(f, "IntegerType"),
            MaxType::FloatType => write!(f, "FloatType"),

            MaxType::StringType => write!(f, "StringType"),

            MaxType::BooleanType => write!(f, "BooleanType"),
            MaxType::PossibleType => write!(f, "PossibleType"),

            MaxType::NoType => write!(f, "NoType"),

            // Lists can also write out their element type
            MaxType::ListType(elem) => match elem {
                Some(inner) => write!(f, "ListType<{}>", inner),

                None => write!(f, "ListType"),
            },

            // Dictionaries can also write out the key/value types
            MaxType::DictionaryType(key, val) => match (key, val) {
                (Some(k), Some(v)) => write!(f, "DictionaryType<{}, {}>", k, v),

                _ => write!(f, "DictionaryType"),
            },

            MaxType::TupleType(principals) => {
                let names: Vec<String> = principals.iter().map(|pr| pr.to_string()).collect();
                write!(f, "TupleType<{}>", names.join(", "))
            }

            MaxType::CoroutineType => write!(f, "CoroutineType"),
            MaxType::TaskType(_) => write!(f, "TaskType"),
            MaxType::ObjectType(obj) => write!(f, "{}", obj),

            MaxType::EnumType(enum_name) => write!(f, "{}", enum_name)
        }
    }
}


// ------------------- \\
// - PARAMETER TYPES - \\
// ------------------- \\


/// A structure that defines what kind of parameter is within a task.
/// Required: A required argument.
/// Optional: May be inputted, but not necessary to run the task.
/// Variadic: May have an infinite number of trailing arguments.
#[derive(Debug, Clone, PartialEq)]
pub enum CodeParamKind {
    Required(Option<MaxType>),
    Optional(Option<MaxType>),
    Variadic(Option<MaxType>),
}

impl CodeParamKind {
    /// (min, max) argument counts for a signature. `max` is None when variadic.
    pub fn arity_range(kinds: &[CodeParamKind]) -> (usize, Option<usize>) {
        let mut min = 0;
        let mut max = Some(0);

        for kind in kinds {
            match kind {
                CodeParamKind::Required(_) => { min += 1; max = max.map(|m| m + 1); }
                CodeParamKind::Optional(_) => { max = max.map(|m| m + 1); }
                CodeParamKind::Variadic(_) => { max = None; }
            }
        }

        (min, max)
    }

    /// Validates the arity of the given Param kinds, in order, and the count of arguments given
    pub fn validate_arity(kinds: &[CodeParamKind], count: usize) -> Result<(), String> {
        let (min, max) = Self::arity_range(kinds);

        if count < min {
            return Err(format!("expected at least {} argument(s), but got {}", min, count));
        }
        if let Some(maximum) = max && count > maximum {
            return Err(format!("expected at most {} argument(s), but got {}", maximum, count));
        }

        Ok(())
    }
}


// ---------------- \\
// --- OPERANDS --- \\
// ---------------- \\

/// The operand inside a Store instruction
#[derive(Debug, Clone, PartialEq)]
pub struct StoreOperand {
    pub name: String,
    pub modifiers: Modifiers,
    pub max_type: Option<MaxType>,
    pub resort_value: Option<ConstValue>
}

/// The operand inside an Update instruction
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateOperand {
    pub name: String,
    pub operation: UpdateOperation
}

/// An operand that allows both indexing and updating the index
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateIndexOperand {
    pub operation: UpdateOperation,
    pub target_name: Option<String>
}

/// An operand that helps a Foreach loop work
#[derive(Debug, Clone, PartialEq)]
pub struct ForeachOperand {
    pub collection_slot: u64,
    pub index_slot: u64,
    pub declarations: Vec<String>,
    pub variable_type: Option<MaxType>
}

/// An operand that gives the member access info
#[derive(Debug, Clone, PartialEq)]
pub struct MemberAccessOperand {
    pub member_name: String,
    pub access_type: MemberAccessType
}

/// Match kinds for the `Op::Match`. Comparing is not included as it is
/// already well-handled by the `Op::Compare` code
#[derive(Debug, Clone, PartialEq)]
pub enum MatchKind {
    Value,
    Range,
    Type(MaxType, u64),
}


// -------------------- \\
// --- TASK CALLING --- \\
// -------------------- \\


/// The structure of a parameter within Task creation
#[derive(Debug, Clone, PartialEq)]
pub struct CodeParameter {
    pub name: String,
    pub parameter_kind: CodeParamKind
}

/// An operand that feeds us the info to create a task
#[derive(Debug, Clone, PartialEq)]
pub struct TaskInfo {
    pub entry_point: u64,
    pub parameters: Vec<CodeParameter>,
    pub return_type: Option<MaxType>
}

/// An operand that provides the needed requirements to call a function
#[derive(Debug, Clone, PartialEq)]
pub struct TaskCallOperand {
    pub target: Option<String>, // This is an optional field for the library/target name
    pub name: String,
    pub argument_count: u64,
    pub has_instance_receiver: bool,
    pub is_property_accessor: bool
}

/// An operand specific to calling a super object property
#[derive(Debug, Clone, PartialEq)]
pub struct SuperCallOperand {
    pub module: Option<String>,
    /// The super-object to call, **not** the inheritor
    pub object: String,
    pub name: String,
    pub argument_count: u64
}


// ------------------- \\
// ------ ENUMS ------ \\
// ------------------- \\


/// A single enum member, exactly as the compiler emits it.
/// Used by the VM at runtime as well, so no conversion is needed.
#[derive(Debug, Clone, PartialEq)]
pub struct EnumMember {
    // So many fields, gotta keep track of them all
    /// The direct name of the enum member, unique to it's members category
    pub name: String,
    /// The enumeration value given
    pub enumerable: i64,
    /// The primary, top-level enum this belongs to
    pub enum_name: String,
    /// The path to this enum, includes going through other members to reach a sub-member
    pub path: Vec<String>,
    /// The sub members this enum splits into
    pub sub_members: Vec<EnumMember>,
    /// A reference to another enum that this member is sub-split into.
    /// Keep in mind that if this is not **None**, `sub_members` must be an empty vector
    pub sub_enum_reference: Option<String>,
    /// The members this one was reached **through** via `$ OtherEnum` references, outermost first.
    /// Empty for members that weren't resolved across a reference
    pub sub_pathing: Vec<(String, Vec<String>)>
}

impl EnumMember {
    /// The Enum name attached with the path to this member
    pub fn full_name(&self) -> String {
        if let Some(first_path) = self.sub_pathing.first() {
            let enum_name = &first_path.0;
            let mut pathing: Vec<String> = Vec::new();
            for (_, path) in &self.sub_pathing {
                pathing.extend(path.clone());
            }
            return format!("{}.{}.{}",
                enum_name, pathing.join("."), self.path.join("."));
        }
        format!("{}.{}", self.enum_name, self.path.join("."))
    }

    /// Same enum *and* same route inside it. Deliberately ignores `enumerable`.\
    /// Sub-pathing is also used for sub-enum referenced members
    pub fn is_same_member(&self, other: &EnumMember) -> bool {
        (self.enum_name == other.enum_name || other.sub_pathing.iter().any(|(e, _)| *e == self.enum_name)) && self.path == other.path
    }

    /// Finds if this member is the same member as `ancestor`, or anywhere **beneath** it.
    pub fn is_within(&self, ancestor: &EnumMember) -> bool {
        let beneath = |e: &str, p: &[String]| e == ancestor.enum_name && p.starts_with(&ancestor.path);
        // Rely either on direct pathing, or using sub-pathing
        beneath(&self.enum_name, &self.path) || self.sub_pathing.iter().any(|(enum_name, path)| beneath(enum_name, path))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumStructure {
    pub identifier: String,
    pub enum_members: Vec<EnumMember>,
}


// ------------------- \\
// - PARAMETER TYPES - \\
// ------------------- \\


/// Visibility attributes; The 'Protected' attribute would be rejected
/// before it reaches bytecode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeVisibility {
    Public,
    Private
}

/// Holds the info for a model field. Know that
/// attributes placed upon a declaration are different
/// from it's modifiers.
/// 
/// A *static* variable can also be *fixed*, and a *private*
/// variable can also be *open*.
/// 
/// Note that `is_override` is not provided as that should be
/// solved during compile-time.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldInfo {
    pub name: String,
    pub visibility: CodeVisibility,
    pub is_static: bool,
    pub modifiers: Modifiers,
    pub max_type: Option<MaxType>,
    pub static_value: Option<ConstValue>,
}

/// Info to derive a method from it's model. Note that
/// the model itself is not stored here, but the model
/// will store this to act as the *parent*.
/// 
/// Do **NOT** confuse this with `TaskInfo`. Think of
/// a method as instructions tied to a specific object/model.
#[derive(Debug, Clone, PartialEq)]
pub struct MethodInfo {
    pub name: String,
    pub visibility: CodeVisibility,
    pub is_static: bool,
    /// The task info is held within the method directly
    pub task: MemberTask,
}

/// Represents the kinds a member task of a model can be
#[derive(Debug, Clone, PartialEq)]
pub enum MemberTask {
    Function(TaskInfo),
    Coroutine(CoroutineInfo)
}

/// Structure that points towards a name, whether in this module (`module` is none)
/// or in another module (name contained in `module: Some(name)`).
#[derive(Debug, Clone, PartialEq)]
pub struct ParentReference {
    pub module: Option<String>,
    pub name: String
}

/// An Object Structure. It holds names, parameters, the **initialiser entry**,
/// fields and methods. This is also a Struct's *Structure*
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectLikeStructure {
    pub is_struct: bool,
    pub module_name: String,
    pub identifier: String,
    pub parent: Option<ParentReference>,
    /// Constructor parameters
    pub parameters: Vec<CodeParameter>,
    /// Where to initialise object instances from
    pub initialiser_entry: u64,
    /// These are in order of the declarations
    pub fields: Vec<FieldInfo>,
    /// Note that static methods (marked by `is_static` within `MethodInfo`)
    /// are called by a **static** caller rather than a normal instance caller
    pub methods: Vec<MethodInfo>,
}

/// Operand to construct a new object
#[derive(Debug, Clone, PartialEq)]
pub struct ConstructOperand {
    pub module: Option<String>,
    pub object: String,
    pub argument_count: u64
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkedObject {
    pub structure: Arc<ObjectLikeStructure>,
    /// Each `FieldInfo` is stored with an Arc reference to it's object owner
    pub fields: Vec<(Arc<ObjectLikeStructure>, FieldInfo)>,
    /// Each `MethodInfo` is stored with an Arc reference to it's object owner.\
    /// Oh GREAT Comment-and-Paste, dude!
    pub methods: Vec<(Arc<ObjectLikeStructure>, MethodInfo)>,
}


// ------------------- \\
// ----- LAMBDAS ----- \\
// ------------------- \\


/// The VMs representation of the Bytecode Chunk class from the C# Compiler
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub instructions: Arc<Vec<Op>>
}

/// An operand that enters a lambda into the VM. Lambdas are stored with an ID
#[derive(Debug, Clone, PartialEq)]
pub struct LambdaOperand {
    pub id: u64,
    pub arity: u64,
    pub parameters: Vec<CodeParameter>,
    pub captured: Vec<String>,
    pub chunk: std::sync::Arc<Chunk>
}


// ------------------ \\
// --- COROUTINES --- \\
// ------------------ \\

/// An operand that provides the info to create a new coroutine instance
#[derive(Debug, Clone, PartialEq)]
pub struct CoroutineInfo {
    pub entry_point: u64,
    pub return_type: Option<MaxType>
}

// ------------ \\
// --- MAIN --- \\
// ------------ \\

/// The Bytecode object that contains all instructions, tasks, etc..., for the VM to read.
/// All fields are wrapped in Arcs in order to allow easy cloning from Bytecode to Bytecode.
#[derive(Debug, Clone)]
pub struct Bytecode {
    pub instructions: Arc<Vec<Op>>,
    pub tasks: Arc<HashMap<String, TaskInfo>>,
    pub objects: Arc<HashMap<String, ObjectLikeStructure>>,
    pub coroutines: Arc<HashMap<String, CoroutineInfo>>,
    pub enums: Arc<HashMap<String, EnumStructure>>
}

impl Bytecode {
    pub fn empty() -> Self {
        Bytecode { instructions: Arc::default(), tasks: Arc::default(), objects: Arc::default(), coroutines: Arc::default(), enums: Arc::default() }
    }
}