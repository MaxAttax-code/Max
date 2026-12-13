use max_bytecode::*;
use max_compiler::error::{RuntimeError};
use max_compiler::project::MAIN_MODULE;
use crate::natives::NativeRegistry;
use std::sync::Arc;
use std::{cell::RefCell, rc::Rc};
use std::{panic};
use std::{collections::{HashMap, HashSet}, fmt::{self}, vec};
use std::rc::Weak;


/*
    -------------------
    --- VALUE TYPES ---
    -------------------
*/

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),

    Integer(i64),
    Float(f64),

    List(Rc<RefCell<ListValue>>),
    Dictionary(Rc<RefCell<DictionaryValue>>),
    Tuple(Rc<RefCell<TupleValue>>),

    Boolean(bool),
    Possible(PossibleHandle),

    Coroutine(CoroutineHandle), // Special: Coroutines are tasks and variable Values too!
    Lambda(RuntimeLambda), // Given a RuntimeLambda instance to work with

    EnumDefinition(EnumStructure), // Allow standalone and typing
    EnumMember(EnumMember), // An enum member alone

    ObjectDefinition(Arc<ObjectLikeStructure>), // Specific to object definitions (Structs can't have static properties anyways)
    ObjectLike(ObjectLikeHandle), // An actual Object/Struct instance, carrying it's name
    
    Nil
}

/// A structure that holds a Variable Entry contained with the scopes of the Virtual Machine
/// Includes, the value as well as the type or resort value if considered
#[derive(Debug, Clone, PartialEq)]
pub struct VariableEntry {
    /// The value is stored within an Rc smart pointer. Please keep that in mind.
    pub value: std::rc::Rc<std::cell::RefCell<Value>>,
    pub modifiers: Modifiers,
    pub max_type: Option<MaxType>,
    pub resort_value: Option<ConstValue>,
}

impl VariableEntry {
    pub fn new(nvalue: Value, modifiers: Modifiers, typing: Option<MaxType>, resortable: Option<ConstValue>) -> Self {
        Self {
            value: Rc::new(RefCell::new(nvalue)),
            modifiers: modifiers,
            max_type: typing,
            resort_value: resortable
        }
    }
}

/// A special structure that a Lambda value holds.
/// Contains the definition (the lambda metadata),
/// and captures of the local variables from surrounding scopes within the lambda
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeLambda {
    pub definition: Arc<LambdaOperand>,
    pub captures: Arc<HashMap<String, VariableEntry>>,
}

/// A special structure that allows a list value to be borrowed via an RC reference
#[derive(Debug, Clone, PartialEq)]
pub struct ListValue {
    pub element_type: Option<MaxType>,
    pub items: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DictionaryValue {
    pub key_type: Option<MaxType>,
    pub value_type: Option<MaxType>,
    pub allow_duplicates: Option<bool>,
    pub keys: Vec<Value>,
    pub values: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TupleValue {
    /// If you want specify one item in the tuple, the rest must be specified as well
    pub principal_type: Option<Vec<MaxType>>,
    pub items: Vec<Value>,
}

/// A special handle containing a possible signal for a possible value
pub type PossibleHandle = Rc<RefCell<PossibleSignal>>;

/// An enum representing what kind of binding has been attached to a possible signal
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DependencyKey {
    Binding(usize),
    List(usize),
    Dictionary(usize),
    Possible(usize),
}

/// A structure that holds the info for a possible signal, including:
/// - The current evaluated bool (None if not evaluated)
/// - The condition lambda that possible value is running on
/// - The dependencies that the possible signal is attached with
#[derive(Debug, Clone, PartialEq)]
pub struct PossibleSignal {
    pub current: Option<bool>,
    condition: Option<RuntimeLambda>,
    dependencies: HashSet<DependencyKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExecutionState {
    Idle,
    Running,
    Paused,
    Dead
}

#[derive(Debug, Clone, PartialEq)]
pub struct CoroutineInstance {
    pub execution_state: ExecutionState,
    pub return_type: Option<MaxType>,

    /// Where the coroutine currently is. Starts at it's entry point.
    pub instruction_point: u64,

    /// Where the coroutine will start. Never changes
    pub entry_point: u64,

    /// The scopes the coroutine has travelled through.
    /// When the coroutine resumes, it begins from the last saved scope in this list
    pub saved_scopes: Option<Vec<std::sync::Arc<HashMap<String, VariableEntry>>>>,

    pub module_name: String
}

/// A type that holds an Rc Reference to a Coroutine Instance
/// This allows the coroutine to be borrowed and shared rather than cloned
pub type CoroutineHandle = Rc<RefCell<CoroutineInstance>>;

impl CoroutineInstance {
    /// Runs the coroutine. Call this function only when this coroutine is Paused or Idle
    pub fn run(&mut self) {
        self.execution_state = ExecutionState::Running;
    }

    /// Pauses the coroutine. Call this function only when this coroutine is Running
    pub fn pause(&mut self) {
        self.execution_state = ExecutionState::Paused;
    }

    /// Cancels the coroutine, putting it into Idle.
    /// Call this function only when this coroutine is Running or Paused
    pub fn cancel(&mut self) {
        self.execution_state = ExecutionState::Idle;
    }

    /// Kills the current coroutine, rendering it a dead instance.
    /// This function can be called whenever.
    pub fn terminate(&mut self) {
        self.execution_state = ExecutionState::Dead;
    }
}

// Default values for a coroutine instance
impl Default for CoroutineInstance {
    fn default() -> Self {
        Self {
            execution_state: ExecutionState::Idle,
            return_type: None,
            instruction_point: 0,
            entry_point: 0,
            saved_scopes: None,
            module_name: String::new()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectLikeInstance {
    pub definition: Arc<LinkedObject>,
    pub fields: Arc<HashMap<String, VariableEntry>>
}

impl ObjectLikeInstance {
    /// Creates a deep copy of this instance. A deep copy only works for structs,
    /// which `copy_on_store`, whereas objects create a shared reference instead.
    /// 
    /// The definition is `Arc::clone`d from the self-definition, whilst all fields
    /// are rebuilt for the newly returned instance.
    fn deep_copy(&self) -> ObjectLikeInstance {
        // Rebuild the cells, as cloning a `VariableEntry` would share them
        let fields = self.fields.iter().map(|(name, entry)| {
            let value = entry.value.borrow().copy_on_store();   // Nested structs copy, nested objects stay shared. Epic right?
            (name.clone(), VariableEntry::new(value, entry.modifiers, entry.max_type.clone(), entry.resort_value.clone()))
        }).collect();
        ObjectLikeInstance { definition: Arc::clone(&self.definition), fields: Arc::new(fields) }
    }
}

pub type ObjectLikeHandle = Rc<RefCell<ObjectLikeInstance>>;

pub trait ObjectLikeHandleEquality {
    fn eq(&self, other: &Self) -> bool;

    fn ne(&self, other: &Self) -> bool {
        !self.eq(other)
    }
}

impl ObjectLikeHandleEquality for ObjectLikeHandle {
    fn eq(&self, other: &Self) -> bool {
        if Rc::ptr_eq(&self, &other) { return true; }
        let (a, b) = (self.borrow(), other.borrow());
        a.definition.structure.is_struct && b.definition.structure.is_struct
            && a.definition.structure.identifier == b.definition.structure.identifier
            && a.fields == b.fields
    }
}

/// Represents an Object-Like construction in process. This holds the
/// `LinkedObject` that allows inheritance if needed, as well as the
/// `ObjectLikeHandle` instance.
/// 
/// The instance is held from construction in order to allow `this` to
/// be usable during initialisation; The instance is pushed in as a variable.
/// named `this`. Without the instance, `this` would point to *nothing*.
struct Construction {
    linked: Arc<LinkedObject>,
    instance: ObjectLikeHandle,
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Depending on it's typing
            Value::String(s) => write!(f, "{}", s),

            Value::Integer(n) => write!(f, "{}", n),
            Value::Float(fl) => write!(f, "{}", fl),

            Value::List(list) => {
                // We also want to format the inside items too!
                let formatted_items: Vec<String> = list.borrow().items.iter().map(|item| item.to_string()).collect();
                write!(f, "[{}]", formatted_items.join(", "))
            }

            Value::Dictionary(dictionary) => {
                let dictionary = dictionary.borrow();
                // Just an empty one
                if dictionary.keys.is_empty() {
                    return write!(f, "{{}}");
                }

                // Map each key-value pair into a formatted string with indentation (nice formatting, ey?)
                let entries: Vec<String> = dictionary.keys
                    .iter()
                    .zip(dictionary.values.iter())
                    .map(|(k, v)| format!("    ({}, {})", k, v))
                    .collect(); // This is the final Vector

                // Enclose in curly brackets with newline-separated indented entries
                write!(f, "{{\n{}\n}}", entries.join(",\n"))
            }

            Value::Tuple(tuple) => {
                let tuple = tuple.borrow();
                // A tuple of one element or less is not read as a tuple anyways

                let formatted_items: Vec<String> = tuple.items.iter().map(|item| item.to_string()).collect();
                write!(f, "({})", formatted_items.join(", "))
            }

            Value::Boolean(b) => write!(f, "{}", b),
            Value::Possible(possible) => match possible.borrow().current {
                // Write either the evaluated bool or possible
                Some(value) => write!(f, "{}", value),
                None => write!(f, "possible"),
            },

            Value::Coroutine(coroutine) => write!(f, "{:#?}", coroutine.borrow()),
            Value::Lambda(lambda) => write!(f, "lambda#{}", lambda.definition.id),

            Value::EnumDefinition(enums) => write!(f, "{}: {:#?}", enums.identifier, enums.enum_members),
            Value::EnumMember(memb) => write!(f, "{}", memb.full_name()),

            Value::ObjectDefinition(obj) => write!(f, "Object {}", obj.identifier),
            Value::ObjectLike(obj_inst) => write!(f, "<{} Instance>", obj_inst.borrow().definition.structure.identifier),

            Value::Nil => write!(f, "nil"),
        }
    }
}

// What's very nice about implementing unto Value is that now ANY Value object can use this!
impl Value {

    /// Create a new possible value, including it's PossibleSignal handle
    pub fn new_possible() -> Self {
        Value::Possible(Rc::new(RefCell::new(PossibleSignal {
            current: None,
            condition: None,
            dependencies: HashSet::new(),
        })))
    }

    /// Checks if the value, if a possible, has it's evaluation as None
    fn is_pending_possible(&self) -> bool {
        matches!(self, Value::Possible(possible) if possible.borrow().current.is_none())
    }

    /// Checks if the value, if a possible, has it's current evaluation finished
    fn resolved_possible(&self) -> Option<bool> {
        match self {
            Value::Possible(possible) => possible.borrow().current,
            _ => None,
        }
    }

    /// Reads a boolean-like value. Some(bool) when decided, None while a possible is unresolved.
    /// Anything that isn't a boolean or possible is an error.
    pub fn boolean_state(&self) -> Option<bool> {
        match self {
            Value::Boolean(b) => Some(*b),
            Value::Possible(p) => p.borrow().current,
            other => panic!("Expected a boolean or possible, got '{}'", other),
        }
    }

    /// Performs the logic AND gate on two values
    pub fn logical_and(left: &Value, right: &Value) -> Value {
        match (left.boolean_state(), right.boolean_state()) {
            (Some(false), _) | (_, Some(false)) => Value::Boolean(false),
            (Some(true), Some(true)) => Value::Boolean(true),
            _ => Value::new_possible(),
        }
    }

    /// Performs the logic OR gate on two valuess
    pub fn logical_or(left: &Value, right: &Value) -> Value {
        match (left.boolean_state(), right.boolean_state()) {
            (Some(true), _) | (_, Some(true)) => Value::Boolean(true),
            (Some(false), Some(false)) => Value::Boolean(false),
            _ => Value::new_possible(),
        }
    }

    /// Helper function to quickly create a list value containing a reference of the given arguments.
    pub fn new_list(element_type: Option<MaxType>, items: Vec<Value>) -> Self {
        Value::List(Rc::new(RefCell::new(ListValue { element_type, items })))
    }

    /// Helper function to quickly create a dictionary value via all the arguments given.
    pub fn new_dictionary(
        key_type: Option<MaxType>,
        value_type: Option<MaxType>,
        allow_duplicates: Option<bool>,
        keys: Vec<Value>,
        values: Vec<Value>,
    ) -> Self {
        Value::Dictionary(Rc::new(RefCell::new(DictionaryValue {
            key_type,
            value_type,
            allow_duplicates,
            keys,
            values,
        })))
    }

    pub fn new_tuple(principal_type: Option<Vec<MaxType>>, items: Vec<Value>) -> Self {
        Value::Tuple(Rc::new(RefCell::new(TupleValue { principal_type, items })))
    }

    /// Helper function to quicky create a new Object-like value form the given instance
    pub fn new_object_like(handle: ObjectLikeInstance) -> Self {
        Value::ObjectLike(Rc::new(RefCell::new(handle)))
    }

    /// Intakes an `&ConstValue` to read and output a valid `Value`
    pub fn from_const(const_val: &ConstValue) -> Value {
        match const_val {
            ConstValue::Str(s) => Value::String(s.clone()),
            ConstValue::Integer(i) => Value::Integer(*i),
            ConstValue::Float(f) => Value::Float(*f),
            ConstValue::Boolean(b) => Value::Boolean(*b),
            ConstValue::Possible => Value::new_possible(),
            ConstValue::Nil => Value::Nil,
            ConstValue::List(l) => Value::new_list(
                None,
                l.iter().map(|c|
                    Value::from_const(c)
                )
                .collect::<Vec<Value>>()
            ),
            ConstValue::Dictionary(d) => {
                // A lil' process to extract keys and values
                let (keys, values): (Vec<Value>, Vec<Value>) = d.iter().map(
                    |(k, v)| (Value::from_const(k), Value::from_const(v))
                ).collect();
                
                Value::new_dictionary(
                    None,
                    None,
                    None,
                    keys,
                    values,
                )
            },
            ConstValue::Tuple(t) => Value::new_tuple(
                None,
                t.iter().map(|c|
                    Value::from_const(c)
                ).collect()
            ),
        }
    }

    /// Evaluates equality ("==") matching the three valued logic of Boolean-Likes as well
    pub fn evaluate_equal(&self, other: &Value) -> Value {
        // If a resolved possible, evaluate it and the other
        if let Some(value) = self.resolved_possible() {
            return Value::Boolean(value).evaluate_equal(other);
        }
        // Same for other-side logic
        if let Some(value) = other.resolved_possible() {
            return self.evaluate_equal(&Value::Boolean(value));
        }

        match (self, other) {
            // A very possible comparison! Possible takes the highest priority (since it could be false, and false == (possible as false) is true!)
            (Value::Possible(l_poss), r_val) => {
                let current = l_poss.borrow().current;
                if current.is_some() {
                    r_val.evaluate_equal(&Value::Boolean(l_poss.borrow().current.unwrap()))
                }
                else {
                    Value::new_possible()
                }
            }
            (l_val, Value::Possible(r_poss)) => {
                let current = r_poss.borrow().current;
                if current.is_some() {
                    l_val.evaluate_equal(&Value::Boolean(r_poss.borrow().current.unwrap()))
                }
                else {
                    Value::new_possible()
                }
            }

            // False takes next priority when comparing booleans
            (Value::Boolean(false), _) | (_, Value::Boolean(false)) => Value::Boolean(false),

            // A True comparison
            (Value::Boolean(true), Value::Boolean(true)) => Value::Boolean(true),

            // Just the normie types
            (Value::Integer(a), Value::Integer(b)) => Value::Boolean(a == b),
            (Value::Float(a), Value::Float(b)) => Value::Boolean(a == b),
            (Value::Integer(a), Value::Float(b)) => Value::Boolean((*a as f64) == *b),
            (Value::Float(a), Value::Integer(b)) => Value::Boolean(*a == (*b as f64)),

            (Value::String(a), Value::String(b)) => Value::Boolean(a == b),
            (Value::Nil, Value::Nil) => Value::Boolean(true),

            // With lists and dictionaries, the element types do not matter
            (Value::List(l1), Value::List(l2)) => Value::Boolean(l1.borrow().items == l2.borrow().items),
            (Value::Dictionary(d1), Value::Dictionary(d2)) => {
                let d1 = d1.borrow(); let d2 = d2.borrow();
                let (keys1, values1) = (&d1.keys, &d1.values);
                let (keys2, values2) = (&d2.keys, &d2.values);

                if keys1 == keys2 && values1 == values2 {
                    Value::Boolean(true)
                } else {
                    Value::Boolean(false)
                }
            },

            (Value::Coroutine(co1), Value::Coroutine(co2)) => Value::Boolean(Rc::ptr_eq(co1, co2)),
            (Value::Lambda(lambda1), Value::Lambda(lambda2)) => Value::Boolean(lambda1.definition.id == lambda2.definition.id),

            (Value::EnumDefinition(enum1), Value::EnumDefinition(enum2)) => Value::Boolean(enum1.identifier == enum2.identifier),
            (Value::EnumMember(mem1), Value::EnumMember(mem2)) => Value::Boolean(mem1.is_same_member(mem2)),

            (Value::ObjectDefinition(def1), Value::ObjectDefinition(def2)) => Value::Boolean(def1.identifier == def2.identifier),
            (Value::ObjectLike(obj1), Value::ObjectLike(obj2)) => Value::Boolean(Rc::as_ptr(obj1) == Rc::as_ptr(obj2)),
            (Value::ObjectDefinition(def), Value::ObjectLike(obj)) => Value::Boolean(def.identifier == obj.borrow().definition.structure.identifier),
            (Value::ObjectLike(obj), Value::ObjectDefinition(def)) => Value::Boolean(def.identifier == obj.borrow().definition.structure.identifier),

            _ => Value::Boolean(false),
        }
    }

    /// Evaluates inequality ("!="), with normal and possible logic
    pub fn evaluate_not_equal(&self, other: &Value) -> Value {
        if let Some(value) = self.resolved_possible() {
            return Value::Boolean(value).evaluate_not_equal(other);
        }
        if let Some(value) = other.resolved_possible() {
            return self.evaluate_not_equal(&Value::Boolean(value));
        }
        match (self, other) {
            // Possible takes highest priority for inequality too!
            (Value::Possible(l_poss), r_val) => {
                let current = l_poss.borrow().current;
                if current.is_some() {
                    r_val.evaluate_not_equal(&Value::Boolean(l_poss.borrow().current.unwrap()))
                }
                else {
                    Value::new_possible()
                }
            }
            (l_val, Value::Possible(r_poss)) => {
                let current = r_poss.borrow().current;
                if current.is_some() {
                    l_val.evaluate_not_equal(&Value::Boolean(r_poss.borrow().current.unwrap()))
                }
                else {
                    Value::new_possible()
                }
            }

            // Standard boolean inequality check
            (Value::Boolean(a), Value::Boolean(b)) => Value::Boolean(a != b),

            // Other types fall back to negating equality
            _ => match self.evaluate_equal(other) {
                Value::Boolean(b) => Value::Boolean(!b),
                value if value.is_pending_possible() => Value::new_possible(),

                _ => Value::Boolean(true),
            },
        }
    }

    /// Relational operators (>, >=, <, <=) with Possible propagation
    pub fn evaluate_relational(&self, op: &CompareOp, other: &Value) -> Value {
        // I don't know, possible is pretty weird ay?
        if let Some(value) = self.resolved_possible() {
            return Value::Boolean(value).evaluate_relational(op, other);
        }
        if let Some(value) = other.resolved_possible() {
            return self.evaluate_relational(op, &Value::Boolean(value));
        }
        // If either side is Possible, just return possible. Some say that's impossible 😂
        if self.is_pending_possible() || other.is_pending_possible() {
            return Value::new_possible();
        }

        let is_true = match (self, other) {
            // Integer and float comparisons are handled together as well!
            (Value::Integer(a), Value::Integer(b)) => match op {
                CompareOp::Greater => a > b,
                CompareOp::GreaterEqual => a >= b,
                CompareOp::Lesser => a < b,
                CompareOp::LesserEqual => a <= b,
                _ => false,
            },
            (Value::Float(a), Value::Float(b)) => match op {
                CompareOp::Greater => a > b,
                CompareOp::GreaterEqual => a >= b,
                CompareOp::Lesser => a < b,
                CompareOp::LesserEqual => a <= b,
                _ => false,
            },
            (Value::Integer(a), Value::Float(b)) => match op {
                CompareOp::Greater => (*a as f64) > *b,
                CompareOp::GreaterEqual => (*a as f64) >= *b,
                CompareOp::Lesser => (*a as f64) < *b,
                CompareOp::LesserEqual => (*a as f64) <= *b,
                _ => false,
            },
            (Value::Float(a), Value::Integer(b)) => match op {
                CompareOp::Greater => *a > (*b as f64),
                CompareOp::GreaterEqual => *a >= (*b as f64),
                CompareOp::Lesser => *a < (*b as f64),
                CompareOp::LesserEqual => *a <= (*b as f64),
                _ => false,
            },
            _ => false,
        };

        Value::Boolean(is_true)
    }

    /// More **strict** than assignment; This should be used for `case as T`,
    /// in order to prevent unwanted leniency (such as ints being considered floats).
    pub fn pattern_matching(&self, ty: &MaxType) -> bool {
        match (self, ty) {
            (Value::Nil, _) => false,
            (Value::Integer(_), MaxType::FloatType) => false,
            (Value::Possible(p), MaxType::BooleanType) => p.borrow().current.is_some(),

            _ => VirtualMachine::check_value_compatibility(ty, self)
        }
    }

    /// Gives the runtime string name of the type the value would be
    pub fn get_runtime_typename(&self) -> Option<String> {
        match self {
            Value::String(..) => Some("StringType".into()),

            Value::Integer(..) => Some("IntegerType".into()),
            Value::Float(..) => Some("FloatType".into()),

            Value::Boolean(..) => Some("BooleanType".into()),
            // Remember, differences between if it's evaluated or not!
            Value::Possible(possible) => match possible.borrow().current {
                Some(_) => Some("BooleanType".into()),
                None => Some("PossibleType".into()),
            },

            Value::List(..) => Some("ListType".into()),
            Value::Dictionary(..) => Some("DictionaryType".into()),
            Value::Tuple(..) => Some("TupleType".into()),

            Value::Coroutine(..) => Some("CoroutineType".into()),
            Value::Lambda(..) => Some("LambdaType".into()),

            Value::EnumDefinition(enums) => Some("EnumType-".to_string() + &enums.identifier),
            Value::EnumMember(memb) => Some("EnumMemberType-".to_string() + &memb.enum_name),

            Value::ObjectDefinition(obj) => Some("ObjectType-".to_string() + &obj.identifier),
            Value::ObjectLike(obj) => Some(obj.borrow().definition.structure.identifier.clone()),

            Value::Nil => None
        }
    }

    /// Gets the type the value would be
    pub fn get_type(&self) -> MaxType {
        match self {
            Value::String(..) => MaxType::StringType,

            Value::Integer(..) => MaxType::IntegerType,
            Value::Float(..) => MaxType::FloatType,

            Value::Boolean(..) => MaxType::BooleanType,
            Value::Possible(possible) => match possible.borrow().current {
                Some(_) => MaxType::BooleanType,
                None => MaxType::PossibleType,
            },

            Value::List(..) => Value::get_iterable_type_name(&self),
            Value::Dictionary(..) => Value::get_iterable_type_name(&self),
            Value::Tuple(..) => Value::get_iterable_type_name(&self),

            Value::Coroutine(..) => MaxType::CoroutineType,
            // Keep in mind that the lambdas arity is kept within it's definition (metadata)
            Value::Lambda(lambda) => MaxType::TaskType(lambda.definition.arity as usize),

            Value::EnumDefinition(enums) => MaxType::EnumType(enums.identifier.clone()),
            Value::EnumMember(memb) => MaxType::EnumType(memb.enum_name.clone()),

            Value::ObjectDefinition(obj) => MaxType::ObjectType(obj.identifier.clone()),
            Value::ObjectLike(obj) => MaxType::ObjectType(obj.borrow().definition.structure.identifier.clone()),

            Value::Nil => MaxType::NoType
        }
    }

    pub fn get_iterable_type_name(val: &Value) -> MaxType {
        match val {
            Value::List(l) => MaxType::ListType(l.borrow().element_type.clone().map(Box::new)),

            Value::Dictionary(d) => {
                let d = d.borrow();
                MaxType::DictionaryType(
                    d.key_type.clone().map(Box::new),
                    d.value_type.clone().map(Box::new),
                )
            }

            Value::Tuple(t) => {
                let t = t.borrow();
                MaxType::TupleType(t.principal_type.clone().map_or_else(Vec::new, |mts| mts))
            }

            _ => val.get_type()
        }
    }

    /// Validates that if this Value is a Dictionary, it contains no duplicate keys.
    /// Panics if duplicates are found and `allow_duplicates` is false or None.
    pub fn ensure_no_duplicate_keys(&self) {
        if let Value::Dictionary(dictionary) = self {
            let dictionary = dictionary.borrow();
            // Only enforce if allow_duplicates is false 
            if dictionary.allow_duplicates.unwrap_or(false) == false {
                let mut seen_keys: Vec<&Value> = Vec::new();

                // Move through all keys
                for key in &dictionary.keys {
                    if seen_keys.iter().any(|seen| **seen == *key) {
                        panic!("A non-duplicate dictionary has a duplicate key: {}", key);
                    }
                    seen_keys.push(key);
                }
            }
        }
    }

    /// Used for wherever a value is stored into a new location.
    /// 
    /// E.g. variables, parameters, list slots...
    pub fn copy_on_store(&self) -> Value {
        match self {
            Value::ObjectLike(obj) if obj.borrow().definition.structure.is_struct =>
                Value::new_object_like(obj.borrow().deep_copy()),
                // Otherwise meh
                other => other.clone()
        }
    }
}


/*
    -----------------------
    --- VIRTUAL MACHINE ---
    -----------------------
*/


/// The tracker for task calls and their ip locations, variables and metadata
#[derive(Debug, Clone)]
pub struct CallFrame {
    /// The name of the task being executed
    pub task_info: Option<TaskInfo>,

    /// The (optional) coroutine instance that may be attached to this call. This is independent of `task_info`
    pub coroutine_instance: Option<CoroutineHandle>,

    /// The saved instruction point to jump back to upon returning
    pub return_ip: usize,

    /// The instruction chunk to resume after this call returns.
    pub return_instructions: Arc<Vec<Op>>,

    pub is_lambda: bool,

    /// The base index on the stack on where this frame's arguments and local scoping starts
    pub scope_depth: usize,
    pub module_name: String
}

impl CallFrame {
    pub fn new(task_info: Option<TaskInfo>, coroutine_instance: Option<CoroutineHandle>, return_ip: usize,
                return_instructions: Arc<Vec<Op>>, is_lambda: bool, scope_depth: usize, module_name: String) -> Self
    {
        Self { task_info, coroutine_instance, return_ip, return_instructions, is_lambda, scope_depth, module_name }
    }
}

pub struct VirtualMachine {
    stack: Vec<Value>,
    scopes: Vec<Arc<HashMap<String, VariableEntry>>>,
    /// Specific static scopes. Static scopes belong to their designated objects,
    /// which can be found by the name key of the scope entry
    static_scopes: HashMap<String, Arc<HashMap<String, VariableEntry>>>,
    /// A vector of all constructions of an `ObjectStructure`
    constructions: Vec<Construction>,
    temporaries: HashMap<u64, Value>,
    /// Identical to `temporaries`, but instead stores the `MaxType`s of the temporary slots
    temporary_declared_types: HashMap<u64, MaxType>,

    call_stack: Vec<CallFrame>,
    native_registry: NativeRegistry,

    pub active_instructions: Arc<Vec<Op>>,

    task_definitions: Arc<HashMap<String, TaskInfo>>,
    objects: Arc<HashMap<String, ObjectLikeStructure>>,
    linked: HashMap<String, Arc<LinkedObject>>,
    modules: Arc<HashMap<String, Bytecode>>,
    /// Name of the current module being run
    module_name: String,
    enums: Arc<HashMap<String, EnumStructure>>,

    /// A collector for the dependencies the current possible handles hold
    dependency_collector: Option<Rc<RefCell<HashSet<DependencyKey>>>>,
    /// A Hashmap of subscribers by possible signals
    dependency_subscribers: HashMap<DependencyKey, Vec<Weak<RefCell<PossibleSignal>>>>,
    /// A Hashset of the possible signals being evaluated via their ids
    evaluating_possible: HashSet<usize>,
}

impl VirtualMachine {
    pub fn new() -> Self {
        Self {
            stack: Vec::new(),
            scopes: vec![Arc::default()],
            static_scopes: HashMap::new(),
            constructions: Vec::new(),
            temporaries: HashMap::new(),
            temporary_declared_types: HashMap::new(),
            call_stack: vec![],
            native_registry: NativeRegistry::new(),
            active_instructions: Arc::default(),
            task_definitions: Arc::default(),
            objects: Arc::default(),
            linked: HashMap::new(),
            modules: Arc::default(),
            module_name: String::new(),
            enums: Arc::default(),
            dependency_collector: None,
            dependency_subscribers: HashMap::new(),
            evaluating_possible: HashSet::new(),
        }
    }

    /// The heart of the VM and what allows it to execute all bytecode instructions
    /// Must have a Bytecode param passed in
    pub fn run(&mut self, module_name: String, bytecode: Bytecode) {
        let binding = module_name.clone();
        if let Err(error) = self.run_chunk(module_name, bytecode) {
            eprintln!("Error running file {}: {}", binding, error.message);
        }
    }

    /// Begins executing the first 'main' file found, starting from instruction zero
    pub fn run_main(&mut self) {
        // Start execution by fetching "main" from the modules map
        let main_module = self.modules.get(MAIN_MODULE).cloned().expect("No main.max file inside modules found!");

        // Begin execution loop starting at instruction 0 in mainD
        if let Err(error) = self.run_chunk(String::from(MAIN_MODULE), main_module) {
            eprintln!("Error running main.max: {}", error.message);
        }
    }

    /// The function that runs through any bytecode given.
    /// Although it's used to run the first bytecode that is given,
    /// it can also be used to run other seperate bytecode chunks.
    /// E.g. from a lambda, check out the VM's `call_lambda` function.
    fn run_chunk(&mut self, module_name: String, bytecode: Bytecode) -> Result<(), RuntimeError> {
        self.module_name = module_name;

        self.task_definitions = Arc::clone(&bytecode.tasks); // Give ourselves the current tasks defined
        // The main instructions that were given to us by the json
        let main_instructions = Arc::clone(&bytecode.instructions);

        /*
            The active instructions that are currently being executed.
            These instructions are mutable, meaning they can change around.
            However they should ALWAYS fallback to the main instructions when they are finished!
        */
        let mut active_instructions = Arc::clone(&main_instructions);
        self.active_instructions = Arc::clone(&active_instructions);

        let mut ip = 0; // The instruction pointer

        // We use a while loop in order to allow ip to be mutable and changed within the loop!
        while ip < active_instructions.len() {
            let current = Arc::clone(&active_instructions);
            let op = &current[ip];

            match op {
                Op::Constant(c) => {
                    // Get value
                    match c {
                        ConstValue::Str(s) => {
                            self.stack.push(Value::String(s.clone()));
                        }
                        ConstValue::Integer(i) => {
                            self.stack.push(Value::Integer(*i));
                        }
                        ConstValue::Float(f) => {
                            self.stack.push(Value::Float(*f));
                        }
                        ConstValue::Boolean(b) => {
                            self.stack.push(Value::Boolean(*b));
                        }
                        ConstValue::Possible => {
                            self.stack.push(Value::new_possible());
                        }
                        ConstValue::Nil => {
                            self.stack.push(Value::Nil);
                        }
                        _ => {
                            return Self::runtime_error(format!("{:?} is not a ConstValue meant to be intaken by Op::Constant", c))
                        }
                    }
                }

                Op::MakeList(number) => {
                    let items_count = *number as i32;
                    let mut listables: Vec<Value> = Vec::new();

                    for _ in 0..items_count {
                        let item = self.stack.pop().unwrap_or(Value::Nil);
                        // Insert at the beginning
                        listables.insert(0, item.copy_on_store());
                    }

                    self.stack.push(Value::new_list(None, listables));
                }

                Op::MakeDictionary(amount) => {
                    let entry_count = *amount as i32;
                    let mut keys_list: Vec<Value> = Vec::new();
                    let mut values_list: Vec<Value> = Vec::new();

                    for _ in 0..entry_count {
                        // We pop value first because we are starting from the top of the stack. Remember?
                        let val = self.stack.pop().unwrap_or(Value::Nil);
                        let key = self.stack.pop().unwrap_or(Value::Nil);

                        // Validate typing
                        if !MaxType::DictionaryType(None, None).valid_dictkey_type(&key.get_type()) {
                            return Self::runtime_error("Invalid Dictionary key type");
                        }

                        // We insert it at the beginning, because AGAIN!
                        // We are taking values from popping the stack, which is in reverse order!
                        keys_list.insert(0, key.copy_on_store());
                        values_list.insert(0, val.copy_on_store());
                    }

                    let dictionary = Value::new_dictionary(None, None, None, keys_list, values_list);
                    dictionary.ensure_no_duplicate_keys();

                    self.stack.push(dictionary);
                }

                Op::MakeTuple(number) => {
                    let items_count = *number as i32;
                    let mut items: Vec<Value> = Vec::new();

                    for _ in 0..items_count {
                        let item = self.stack.pop().unwrap_or(Value::Nil);
                        items.insert(0, item.copy_on_store());
                    }

                    self.stack.push(Value::new_tuple(None, items))
                }

                Op::CreateCoroutine(coroutine_info) => {
                    let inst: CoroutineInstance
                        = CoroutineInstance { execution_state: ExecutionState::Idle, return_type: coroutine_info.return_type.clone(),
                                                instruction_point: coroutine_info.entry_point, entry_point: coroutine_info.entry_point,
                                                saved_scopes: None, module_name: self.module_name.clone() };

                    self.stack.push(Value::Coroutine(Rc::new(RefCell::new(inst))));
                }

                Op::DefineEnum(enum_info) => {
                    let bound = enum_info.identifier.clone();

                    // Push in the new enum
                    // Ye that's it
                    Arc::make_mut(&mut self.enums).insert(bound, enum_info.clone());
                }

                Op::DefineObject(object_info) => {
                    let bound = object_info.identifier.clone();

                    Arc::make_mut(&mut self.objects).insert(bound, object_info.clone());
                }

                // field: lambda_cache: HashMap<u64, Arc<LambdaOperand>>

                Op::Lambda(lambda) => {
                    let mut captures = HashMap::new();
                    // Input them captures!
                    for name in &lambda.captured {
                        let entry = self.scopes.iter().rev().find_map(|scope| scope.get(name));
                        if let Some(entry) = entry {
                            captures.insert(name.clone(), entry.clone());
                        } else {
                            return Self::runtime_error(format!("[IP {:04}] Captured variable '{}' is not defined.", ip, name));
                        }
                    }

                    // Push, as always
                    self.stack.push(Value::Lambda(RuntimeLambda {
                        definition: lambda.to_owned(),
                        captures: Arc::new(captures),
                    }));
                }

                Op::MemberAccess(operand) => {
                    // Match based on the access type sent by the compiler ("Module", "Enum", etc.)
                    // So it's like Candy Crush all over again
                    match operand.access_type {
                        MemberAccessType::Module => {
                            // Let us pop the module name like a balloon off the stack
                            let target_val = self.stack.pop().unwrap_or(Value::Nil);
                            let module_name = match target_val {
                                Value::String(s) => s,
                                _ => return Self::runtime_error(format!("[IP {:04}] Expected module name string on stack, got {:?}", ip, target_val)),
                            };

                            // Look up the imported module
                            if let Some(module_bytecode) = self.modules.get(&module_name) {
                                // Check if the member is an enum inside this module
                                if let Some(enum_info) = module_bytecode.enums.get(&operand.member_name).cloned() {
                                    let enum_def = Value::EnumDefinition(enum_info);
                                    
                                    // Now, push the resolved EnumDefinition onto the stack!
                                    self.stack.push(enum_def);
                                }
                                // Or like... maybe an object!
                                else if let Some(object_info) = module_bytecode.objects.get(&operand.member_name).cloned() {
                                    let object_def = Value::ObjectDefinition(Arc::new(object_info));

                                    self.stack.push(object_def);
                                }
                                // Twas a coroutine instead?
                                else if let Some(coroutine_info) = module_bytecode.coroutines.get(&operand.member_name) {
                                    let instance = CoroutineInstance {
                                        execution_state: ExecutionState::Idle,
                                        return_type: coroutine_info.return_type.clone(),
                                        instruction_point: coroutine_info.entry_point,
                                        entry_point: coroutine_info.entry_point,
                                        saved_scopes: None,
                                        module_name: module_name.clone(),
                                    };
                                    self.stack.push(Value::Coroutine(Rc::new(RefCell::new(instance))));
                                } 
                                else {
                                    return Self::runtime_error(format!(
                                        "[IP {:04}] Member '{}' not found in imported module '{}'",
                                        ip, operand.member_name, module_name
                                    ));
                                }
                            } else {
                                panic!("[IP {:04}] Module '{}' not found", ip, module_name);
                            }
                        }

                        MemberAccessType::Enum => {
                            // Else pop the EnumDefinition that was pushed by the previous access
                            let target_val = self.stack.pop().unwrap_or(Value::Nil);
                            let enum_struct = match target_val {
                                Value::EnumDefinition(e) => e,
                                _ => return Self::runtime_error(format!("[IP {:04}] Expected EnumDefinition on stack for enum member access, got {:?}", ip, target_val)),
                            };

                            // Look up the specific member (e.g., "North") inside the enum
                            if let Some(member_value) =
                                enum_struct.enum_members.into_iter().find(|mem| mem.name == operand.member_name)
                            {
                                // Push the final resolved enum member value onto the stack
                                self.stack.push(Value::EnumMember(member_value));
                            }
                            else {
                                return Self::runtime_error(format!("[IP {:04}] No member found for enum '{}' by the name '{}'", ip, enum_struct.identifier, operand.member_name))
                            }
                        }

                        MemberAccessType::EnumMember => {
                            let target_val = self.stack.pop().unwrap_or(Value::Nil);
                            // Get the parent. It MUST be an EnumMember... for obvious reasons
                            let parent = match target_val {
                                Value::EnumMember(m) => m,
                                _ => return Self::runtime_error(format!("[IP {:04}] Expected an enum member on the stack, got {:?}", ip, target_val)),
                            };

                            // Now get the sub-member
                            let proto = self.find_sub_member(&parent, &operand.member_name);
                            if let Some(child) = proto {
                                // Push!!!
                                self.stack.push(Value::EnumMember(child));
                            } else {
                                return Self::runtime_error(format!(
                                    "[IP {:04}] '{}' has no sub member '{}'",
                                    ip, parent.full_name(), operand.member_name
                                ))
                            }
                        }

                        MemberAccessType::StaticObject => {
                            // Pop the object...
                            let popped = self.stack.pop();
                            let object_def = popped.as_ref().unwrap_or(&Value::Nil);
                            let obj_struct = match object_def {
                                Value::ObjectDefinition(def) => def,
                                _ => return Self::runtime_error(
                                    format!("[IP {:04}] No object to get static member from", ip)
                                )
                            };

                            // Get the related static scopes
                            let scope = self.static_scope(obj_struct);
                            let entry = scope.get(&operand.member_name);
                            let entry = match entry {
                                Some(v) => v,
                                None => return Self::runtime_error(format!("Could not find static member of '{}' for object '{}'", operand.member_name, obj_struct.identifier))
                            };

                            // Push the borrowed value!
                            self.stack.push(entry.value.borrow().clone())
                        }

                        MemberAccessType::None => {
                            return Self::runtime_error(format!("[IP {:04}] Unknown member access type: '{:?}'", ip, operand.access_type));
                        }
                    }
                }

                // Pretty neat: Both fit in the same hole. But for better readability purposes,
                // Op::SuperConstruct is it's own kind
                Op::Construct(operand) | Op::SuperConstruct(operand) => {
                    self.begin_construction(operand, &mut ip, &mut active_instructions);
                    continue;
                }

                Op::MergeSuperFields => {
                    let parent = self.stack.pop().unwrap_or(Value::Nil);
                    let Value::ObjectLike(parent) = parent else {
                        return Self::runtime_error(format!("[IP {:04}] Super construction did not return an object instance", ip));
                    };
                    let parent_fields = parent.borrow().fields.clone();
                    let Some(child_fields) = self.scopes.last_mut() else {
                        return Self::runtime_error(format!("[IP {:04}] No active child construction scope for inherited fields", ip))
                    };
                    // Merge the parent fields found into the childs!
                    Arc::make_mut(child_fields).extend(parent_fields.iter()
                        .map(|(name, entry)| (name.clone(), entry.clone())));

                    // Now also make the construction handler extend the fields
                    if let Some(construction) = self.constructions.last() {
                        Arc::make_mut(&mut construction.instance.borrow_mut().fields)
                            .extend(parent_fields.iter().map(|(name, entry)| (name.clone(), entry.clone())));
                    }
                }

                // Finishes Contruction by creating a new instance using the `constructions` and `scopes` lists
                Op::FinishConstruct => {
                    // Instance is taken from construction!
                    let Construction { instance, .. } = self.constructions.pop().expect("FinishConstruct without Construct");
                    instance.borrow_mut().fields = self.scopes.pop().expect("the fields scope");

                    self.return_from_task(Some(Value::ObjectLike(instance)), &mut ip, &mut active_instructions);
                    continue;
                }

                // Legit... It just pops from the stack
                Op::Pop => { self.stack.pop(); }


                /*
                 -----------------
                 --- VARIABLES ---
                 -----------------
                */

                
                // Push a new local variable scope onto the stack
                Op::EnterScope => {
                    self.scopes.push(Arc::new(HashMap::new()));
                }

                // Pop the innermost scope, destroying its local variables along with it
                Op::ExitScope => {
                    if self.scopes.len() > 1 {
                        self.scopes.pop();
                    } else {
                        // Error for the global scope
                        return Self::runtime_error(format!("[IP {:04}] Attempted to exit global scope!", ip));
                    }
                }

                Op::Permute(order) => {
                    // Finds the values to be permuted (values ahead of the stack.len() - order.len())
                    let proto = self.stack.len().checked_sub(order.len());
                    if let Some(base) = proto {
                        // From the base onwards (to the end of the stack), collect
                        let pushed: Vec<Value> = self.stack.drain(base..).collect();
                        for &source in order {
                            // Andddd Push!
                            self.stack.push(pushed[source].clone());
                        }
                        /*
                            This is still a really complex way to understand param orders but basically...
                            Say we have a task called foo() that recieves (a, b)
                            If we call foo(b = 2, 1), then the system naturally pushes
                            2 then 1, but 'b' is supposed to come after 'a'!
                            Permute here helps by emitting the order of the params, for example
                            here it would output [1, 0] where 1 signifies the VM that this argument is
                            for param no. 1 (aka 'b' since this is base 0)
                        */
                    }
                    else {
                        return Self::runtime_error(format!("[IP {:04}] Permute needs enough values on the stack", ip))
                    }
                }

                // Store a variable within the most local scope concurrently
                Op::Store(var_info) => {
                    // See that `copy_on_store` will be called wherever a value is stored into a new location
                    let mut val = self.stack.pop().unwrap_or(Value::Nil).copy_on_store();

                    // Get resort value if possible without moving the option out of var_info. (aka not stealing the child from it's mother)
                    let resort_value = var_info.resort_value.as_ref();
                    
                    // We map the json to get any value within (which for the resortValue would the "Value", look at any json files to see this!)
                    let resort_val: Option<&ConstValue> = resort_value.map(|c| c);

                    if &val == &Value::Nil && let Some(resortable) = resort_val {

                        let val_resortable = Value::from_const(resortable);

                        // Yep, checking for this as well!
                        if let Some(resort_checkable) = &var_info.max_type {
                            Self::ensure_compatibility(resort_checkable, &val_resortable);
                        }

                        // Immediately update!
                        val = val_resortable;
                    }

                    // Lotta type checking!
                    if let Some(type_checkable) = &var_info.max_type {
                        Self::ensure_compatibility(type_checkable, &val);
                        // Also attach the element types to the given val if needed
                        Self::tag_collection_type(type_checkable, &val);
                    }

                    let entry = VariableEntry::new(
                        val, var_info.modifiers, var_info.max_type.clone(), resort_val.cloned(),
                    );
                    
                    let existing = self.lookup_variable(&var_info.name);

                    /*
                        Does the found variable (already declared) allow shadowing?
                        Be aware that this finds the FIRST existing variable, so if it finds a variable shadowing another variable...
                        And THAT variable does not have shadowing allows, then this fails!
                    */ 
                    if let Some(found) = existing && !found.modifiers.open {
                        return Self::runtime_error(format!("[IP {:04}] Cannot redeclare a variable! Modify the original variable to be open if needed.", ip))
                    }

                    let proto_current_scope = self.scopes.last_mut();
                    if let Some(mut current_scope) = proto_current_scope {
                        let current_scope = Arc::make_mut(&mut current_scope);
                        current_scope.insert(var_info.name.clone(), entry.clone());
                        // Specific to constructions: A construction instance will also update it's field with the declaration!
                        if let Some(construction) = self.constructions.last()
                            && construction.linked.fields.iter().any(|(_, field)| field.name == var_info.name)
                        {
                            Arc::make_mut(&mut construction.instance.borrow_mut().fields)
                                .insert(var_info.name.clone(), entry);
                        }
                    }
                    else {
                        return Self::runtime_error(format!("[IP {:04}] Scopes stack is empty", ip));
                    }
                }

                Op::TemporaryStore(operand) => {
                    // Check for value popped and index in operand
                    if let Some(val) = &self.stack.pop() {
                        let slot: u64 = *operand;

                        // Now insert!
                        self.temporaries.insert(slot, val.clone());
                    }
                    else {
                        return Self::runtime_error(format!("[IP {:04}] No value found to store in temporaries.", ip));
                    }
                }

                Op::TemporaryStoreMatch(slot, source_variable) => {
                    if let Some(value) = self.stack.pop() {
                        self.temporaries.insert(*slot, value);
                        let declared_type = source_variable.as_deref()
                            .and_then(|name| self.lookup_variable(name))
                            .and_then(|entry| entry.max_type.clone());

                        if let Some(declared_type) = declared_type {
                            self.temporary_declared_types.insert(*slot, declared_type);
                        } else {
                            self.temporary_declared_types.remove(slot);
                        }
                    } else {
                        return Self::runtime_error(format!("[IP {:04}] No value found to store in match temporary.", ip));
                    }
                }
                
                // Load a variable from the current scope or parent scopes
                // Scoping prevents scopes that were destroyed from being called
                Op::Load(name) => {
                    let mut found_binding: Option<Rc<RefCell<Value>>> = None;

                    // Check through each scope, and when the name is found, break with the new value
                    // Btw, reverse the scopes to start from the innermost one!
                    if let Some(found_var) = self.lookup_variable(name) {
                        found_binding = Some(Rc::clone(&found_var.value));
                    }

                    // Update here
                    if let Some(binding) = found_binding {
                        // This whole process if way more complicated than you think due to possible handle dependencies
                        // This checks if a dependency upon the variable value was placed
                        self.track_dependency(DependencyKey::Binding(Rc::as_ptr(&binding) as usize));

                        let val = binding.borrow().clone();
                        match &val {
                            // Same here for lists and dictionaries, though they got their own kind of Dependency Key
                            Value::List(list) => self.track_dependency(DependencyKey::List(Rc::as_ptr(list) as usize)),
                            Value::Dictionary(dictionary) => self.track_dependency(DependencyKey::Dictionary(Rc::as_ptr(dictionary) as usize)),

                            // NOTE: Enums can't be changed after being defined, so no dependencies are ever placed upon them

                            _ => {}
                        }

                        if let Value::Possible(possible) = &val {
                            // If the possible is not evalutaed, place a dependency tracker upon it too
                            if possible.borrow().current.is_none() {
                                self.track_dependency(DependencyKey::Possible(Rc::as_ptr(possible) as usize));
                                self.stack.push(val);
                            }
                            else {
                                // Push the possible. We'll have to unfortunately unwrap it ourselves else where
                                self.stack.push(Value::Possible(possible.clone()));
                            }
                        }
                        else {
                            // In the end, it will be pushed into the stack!
                            self.stack.push(val);
                        }
                    }
                    // Check if it's an imported module
                    else if self.modules.contains_key(name) {
                        // Push a string value of the name onto the stack
                        self.stack.push(Value::String(name.to_string()));
                        ip += 1;
                        continue;
                    }
                    else {
                        // No variable found? Let's check enums and objects now

                        let mut found_enums: Option<&EnumStructure> = None;
                        let mut found_objects: Option<&ObjectLikeStructure> = None;

                        for (identifier, enumerator) in self.enums.iter() {
                            if name == identifier {
                                found_enums = Some(enumerator);
                            }
                        }

                        for (identifier, object) in self.objects.iter() {
                            if name == identifier {
                                found_objects = Some(object);
                            }
                        }

                        if let Some(enum_found) = found_enums {
                            let enum_value: Value = Value::EnumDefinition(enum_found.clone());

                            self.stack.push(enum_value);
                        }
                        else if let Some(object_found) = found_objects {
                            let object_value: Value = Value::ObjectDefinition(Arc::new(object_found.clone()));

                            self.stack.push(object_value);
                        }
                        else {
                            return Self::runtime_error(format!("[IP {:04}] Variable or Enum '{}' is not defined in any active scope.", ip, name));
                        }
                    }
                }

                Op::TemporaryLoad(slot) => {
                    // Get object
                    let object = self.temporaries.get(slot);

                    if let Some(obj) = object {
                        // Push as a CLONE
                        self.stack.push(obj.clone());
                    } else {
                        return Self::runtime_error(format!("[IP {:04}] Attempted to load undefined temporary object of slot {}.", ip, slot))
                    }
                }

                // Search from innermost to outermost scope and update an existing variable
                Op::Update(var_info) => {
                    let new_val = self.stack.pop().unwrap_or(Value::Nil);
                    let mut updated = false;
                    let mut changed_binding = None;

                    for scope in self.scopes.iter_mut().rev() {
                        if scope.contains_key(&var_info.name) {
                            let entry: &mut VariableEntry = Arc::make_mut(scope)
                                .get_mut(&var_info.name)
                                .expect("The scope was checked to contain a variable entry, but an error occured");

                            // A fixed variable? Gotta fix this one!
                            if entry.modifiers.fixed {
                                return Self::runtime_error(format!("[IP {:04}] Cannot modify a fixed variable", ip))
                            }

                            // Type safety
                            if let Some(ensurable) = &entry.max_type {
                                Self::ensure_compatibility(ensurable, &new_val);
                            }

                            // Easy reference ip here
                            let easy_ip_ref = Some(Value::Integer(ip as i64));

                            // The variations of updating here too
                            let old_value = entry.value.borrow().clone();
                            let updated_value = match var_info.operation {
                                UpdateOperation::Assign => new_val.copy_on_store(),
                                UpdateOperation::Add => VirtualMachine::add_values(&old_value, &new_val, easy_ip_ref),
                                UpdateOperation::Subtract => VirtualMachine::subtract_values(&old_value, &new_val, easy_ip_ref),
                                UpdateOperation::Multiply => VirtualMachine::multiply_values(&old_value, &new_val, easy_ip_ref),
                                UpdateOperation::Divide => VirtualMachine::divide_values(&old_value, &new_val, easy_ip_ref),
                                UpdateOperation::Modulus => Self::modulo_values(&old_value, &new_val, easy_ip_ref),
                            };

                            // Also check for the resort value if needed
                            let final_val = if updated_value == Value::Nil {
                                Value::from_const(&entry.resort_value.clone().unwrap_or(ConstValue::Nil))
                            } else {
                                updated_value
                            };

                            // Don't worry, the function itself allows duplicates when the dictionary says so
                            final_val.ensure_no_duplicate_keys();

                            // Set the value as the updated, blah blah.
                            *entry.value.borrow_mut() = final_val;
                            // Create a binding to this updated value, so we can update our dependency trackers via
                            changed_binding = Some(Rc::as_ptr(&entry.value) as usize);

                            updated = true;
                            break;
                        }
                    }

                    if !updated {
                        return Self::runtime_error(format!("[IP {:04}] Cannot update undefined variable '{}'", ip, var_info.name));
                    }

                    // Check em trackers like some kind of dog collar!
                    if let Some(binding_id) = changed_binding {
                        self.notify_dependency(DependencyKey::Binding(binding_id));
                    }
                }

                Op::Index => {
                    // Index value -> Target to index
                    if let Some(index) = self.stack.pop() {
                        if let Some(target) = self.stack.pop() {
                            // Don't worry! We can use the Values directly without referencing because, after popping them, they'll be dropped anyways!
                            let evaluated = Self::eval_indexing(index, target);

                            self.stack.push(evaluated);
                        }
                    }
                }

                Op::UpdateIndex(operand) => {
                    // We pop the values in this order
                    // Value to update with -> Index value -> Target to index and update

                    // Clean way of popping the stack thrice
                    match (self.stack.pop(), self.stack.pop(), self.stack.pop()) {
                        (Some(value), Some(index), Some(target)) => {
                            let observed_target = target.clone();
                            let proto_updated_target = VirtualMachine::eval_update_indexing(index, target, value.copy_on_store(), operand.operation);

                            if let Ok(updated_target) = proto_updated_target {
                                // Keep in mind that indexing only applies to collections, so we just run this!
                                self.notify_collection_changed(&observed_target);
                                                            
                                if let Some(target_name) = operand.target_name.clone() {
                                    self.update_variable_value(target_name, updated_target);
                                }
                            }
                            else {
                                return Self::runtime_error(format!("[IP {:04}] Evaluation of updating an index expected an error.", ip))
                            }
                        }

                        // Ensures only when all three are present, it will continue
                        _ => {
                            return Self::runtime_error(format!("[IP {:04}] Not enough items in stack whilst updating an index. This is an issue on the Compilers part", ip));
                        }
                    }
                }

                Op::ForeachNext(operand) => {
                    // Attempt to get the temporary index slot
                    let index = match self.temporaries.get(&operand.index_slot) {
                        Some(Value::Integer(i)) => *i as usize,
                        _ => return Self::runtime_error(format!("[IP {:04}] Foreach index was not initialized", ip)),
                    };

                    // In the collection slot (where the iterable is), attempt to borrow it's count and get the item from the current index (the start)
                    let (item_count, current_item) = match self.temporaries.get(&operand.collection_slot) {
                        Some(Value::List(list)) => {
                            let list = list.borrow();
                            (list.items.len(), list.items.get(index).cloned())
                        }

                        Some(Value::Dictionary(dictionary)) => {
                            let dictionary = dictionary.borrow();
                            if dictionary.keys.len() != dictionary.values.len() {
                                return Self::runtime_error(format!("[IP {:04}] Key/Value count mismatch in dictionary iteration.", ip));
                            }
                            
                            // This *simply* gets all the keys and values, and maps them into a list of key-value pairs!
                            let current_item = dictionary.keys
                                .get(index).zip(dictionary.values.get(index))
                                .map(|(key, value)| Value::new_list(None, vec![key.clone(), value.clone()]));

                            (dictionary.keys.len(), current_item)
                        }

                        Some(Value::String(str)) => {
                            // Remember to return the character count, not bits length!
                            let char_found = str.chars().nth(index).unwrap_or(' ');
                            (str.chars().count(), Some(Value::String(char_found.to_string())))
                        }

                        _ => return Self::runtime_error(format!("[IP {:04}] Can only iterate over an iterable collection", ip)),
                    };

                    if index >= item_count {
                        // We finished? Push false to signify the end of the loop
                        self.stack.push(Value::Boolean(false));
                    } else {
                        // Erring is more useful than unwrapping a default
                        let proto_current_item = current_item;

                        let current_item = match proto_current_item {
                            Some(v) => v.copy_on_store(),
                            None => return Self::runtime_error(format!("[IP {:04}] Foreach item should exist for an in-range index", ip))
                        };

                        // --- MULTI-VARIABLE UNPACKING ---
                        // We go through each declaration item
                        for (var_idx, var_name) in operand.declarations.iter().enumerate() {
                            // Determine the value for this specific variable
                            let val_to_assign = match &current_item {

                                // If the current item is a List, extract the matching element index (determined by the for loop!)
                                Value::List(inner_list) => {
                                    let inner = inner_list.borrow();
                                    inner.items.get(var_idx).cloned().unwrap_or(Value::Nil)
                                }

                                // Otherwise assign the raw item to the first variable
                                _ => if var_idx == 0 { current_item.clone() } else { Value::Nil }
                            };

                            // Scope resolution & Variable assignment
                            let mut var_scope_idx = None;
                            for (idx, scope) in self.scopes.iter().enumerate().rev() {
                                if scope.contains_key(var_name) {
                                    var_scope_idx = Some(idx);
                                    break;
                                }
                            }

                            let proto_scope_idx = var_scope_idx;
                            let scope_idx = match proto_scope_idx {
                                Some(s) => s,
                                None => return Self::runtime_error(format!("[IP {:04}] Variable was not defined yet: {}", ip, var_name))
                            };

                            let mut_scope = Arc::make_mut(&mut self.scopes[scope_idx]);

                            // Set either to the variable if it's already been declared, or create a new one for it
                            let changed_binding = if let Some(entry) = mut_scope.get_mut(var_name) {
                                *entry.value.borrow_mut() = val_to_assign;
                                Some(Rc::as_ptr(&entry.value) as usize)
                            } else {
                                mut_scope.insert(
                                    var_name.clone(),
                                    // BTW, you'll especially see empty modifiers given to Variable entries, as they only apply to declarations
                                    VariableEntry::new(val_to_assign, Modifiers::e_new(), operand.variable_type.clone(), None),
                                );
                                None
                            };

                            // Notify dependencies for reactive/possible bindings
                            if let Some(binding_id) = changed_binding {
                                self.notify_dependency(DependencyKey::Binding(binding_id));
                            }
                        }

                        // Increment loop index in temporaries
                        self.temporaries.insert(
                            operand.index_slot,
                            Value::Integer((index + 1) as i64),
                        );

                        // Once finished with this, we push true to signify the continuation of the loop!
                        self.stack.push(Value::Boolean(true));
                    }
                }

                // Legit just say something. Like what else
                Op::Say => {
                    if let Some(val) = &self.stack.pop() {
                        println!("{}", val);
                    }
                }


                /*
                   -------------
                    ARITHMETICS
                   -------------
                */


                Op::Add => {
                    // We are popping from the stack, so the right value comes first!
                    let right = self.stack.pop().unwrap_or(Value::Nil);
                    let left = self.stack.pop().unwrap_or(Value::Nil);

                    let result = VirtualMachine::add_values(&left, &right, Some(Value::Integer(ip as i64)));

                    self.stack.push(result);
                }

                Op::Subtract => {
                    let right = self.stack.pop().unwrap_or(Value::Nil);
                    let left = self.stack.pop().unwrap_or(Value::Nil);

                    let result = VirtualMachine::subtract_values(&left, &right, Some(Value::Integer(ip as i64)));

                    self.stack.push(result);
                }

                Op::Multiply => {
                    let right = self.stack.pop().unwrap_or(Value::Nil);
                    let left = self.stack.pop().unwrap_or(Value::Nil);

                    let result = VirtualMachine::multiply_values(&left, &right, Some(Value::Integer(ip as i64)));

                    self.stack.push(result);
                }

                Op::Divide => {
                    let right = self.stack.pop().unwrap_or(Value::Nil);
                    let left = self.stack.pop().unwrap_or(Value::Nil);

                    let result = VirtualMachine::divide_values(&left, &right, Some(Value::Integer(ip as i64)));

                    self.stack.push(result);
                }

                Op::Modulus => {
                    let right = self.stack.pop().unwrap_or(Value::Nil);
                    let left = self.stack.pop().unwrap_or(Value::Nil);

                    let result = VirtualMachine::modulo_values(&left, &right, Some(Value::Integer(ip as i64)));

                    self.stack.push(result);
                }

                Op::Compare(operand) => {
                    let right = self.stack.pop().unwrap_or(Value::Nil);
                    let left = self.stack.pop().unwrap_or(Value::Nil);

                    // Represent as  string, else just blank
                    let str_oper = operand;

                    let result = Self::eval_comparison(str_oper, left, right);

                    // Use evaluated value to push in the boolean(-like)!
                    self.stack.push(result);
                }


                /*
                 -----------------
                 ----- LOGIC -----
                 -----------------
                */


                Op::Not => {
                    let val = self.stack.pop().unwrap_or(Value::Nil);
                    
                    // Simply inverse value depending on what value was given
                    self.stack.push(match val.boolean_state() {
                        Some(truth) => Value::Boolean(!truth),
                        None => Value::new_possible(),
                    });
                }

                Op::Negate => {
                    if let Some(val) = self.stack.pop() {
                        // For now, negation only applies to numbers
                        match val {
                            Value::Float(fl) => self.stack.push(Value::Float(-fl)),
                            Value::Integer(int) => self.stack.push(Value::Integer(-int)),

                            _ => return Self::runtime_error(format!("[IP {:04}]] Can only perform negation on integers and floats", ip))
                        }
                    }
                }

                Op::And => {
                    let right = self.stack.pop().unwrap_or(Value::Nil);
                    let left = self.stack.pop().unwrap_or(Value::Nil);
                    self.stack.push(Value::logical_and(&left, &right));
                }
                Op::Or => {
                    let right = self.stack.pop().unwrap_or(Value::Nil);
                    let left = self.stack.pop().unwrap_or(Value::Nil);
                    self.stack.push(Value::logical_or(&left, &right));
                }

                Op::Match(kind) => {
                    let matched = match kind {
                        MatchKind::Value => {
                            let (case, subject) =
                                (self.stack.pop().unwrap_or(Value::Nil), self.stack.pop().unwrap_or(Value::Nil));

                            // Enums are specialised here!
                            Self::match_value(&subject, &case)
                        }

                        MatchKind::Range => {
                            let (high_end, low_end, subject) =
                                (self.stack.pop().unwrap_or(Value::Nil), self.stack.pop().unwrap_or(Value::Nil), self.stack.pop().unwrap_or(Value::Nil));

                            // Again, enum have special cases!
                            self.match_range(&subject, &low_end, &high_end)?
                        }

                        MatchKind::Type(r#type, slot) => {
                            let loaded_temp = self.stack.pop().unwrap_or(Value::Nil);

                            self.temporary_declared_types.get(slot)
                                .map_or_else(
                                    || Value::pattern_matching(&loaded_temp, r#type),
                                    |declared_type| declared_type == r#type,
                                )
                        }
                    };

                    self.stack.push(Value::Boolean(matched));
                }


                /*
                 -------------------
                 ----- CALLING -----
                 -------------------
                */


                Op::Call(call) => {
                    // If there is no target, we search through the scopes to check if a lambda of matching name exists
                    // From there, lambda is given a lambda value. Otherwise None
                    let lambda = if call.target.is_none() {
                        self.scopes.iter().rev().find_map(|scope| {
                            scope.get(&call.name).and_then(|entry| match &*entry.value.borrow() {
                                Value::Lambda(lambda) => Some(lambda.clone()),
                                
                                _ => None,
                            })
                        })
                    } else {
                        None
                    };

                    // If a lambda exists
                    if let Some(lambda) = lambda {
                        // Using it's metadata, we ensure the number of arguments is equal to the lambdas parameter count (arity)
                        let definition = &lambda.definition;
                        if call.argument_count != definition.arity {
                            return Self::runtime_error(
                                format!("[IP {:04}] Lambda '{}' expects {} arguments, but {} were provided", ip, call.name, definition.arity, call.argument_count)
                            );
                        }

                        // Get the arguments
                        let mut arguments = Vec::with_capacity(call.argument_count as usize);
                        for _ in 0..call.argument_count {
                            arguments.push(self.stack.pop().unwrap_or_else(|| panic!("Not enough arguments provided to lambda '{}'", call.name)));
                        }
                        arguments.reverse(); // You should know why by now...

                        let parameter_names = if definition.parameters.len() == definition.arity as usize {
                            // When the parameters are explicitly defined, simply clone them
                            definition.parameters.clone()
                        }
                        else {
                           return Self::runtime_error(format!("[IP {:04}] Lambda '{}' must provide parameter names for its arity", ip, call.name));
                        };

                        // Check!
                        if parameter_names.len() != arguments.len() {
                            return Self::runtime_error(format!("[IP {:04}] Could not determine parameter names for lambda '{}'", ip, call.name));
                        }

                        let mut parameters: HashMap<String, VariableEntry> = HashMap::new();

                        for (param, argument) in parameter_names.into_iter().zip(arguments) {
                            let typing = match param.parameter_kind {
                                CodeParamKind::Required(t) => t,
                                _ => return Err(RuntimeError::new("Can only have Required parameters in a lambda"))
                            };

                            // All the parameters inputted are also inserted into the callscope as declared variables
                            parameters.insert(param.name, VariableEntry::new(
                                argument, Modifiers::e_new(), typing, None )
                            );
                        }

                        // Push into the callstack a new LAMBDA call
                        // This is identifiable by how there is no task info, and the is_lambda bool is marked true!
                        self.call_stack.push(CallFrame {
                            task_info: None,
                            coroutine_instance: None,
                            return_ip: ip + 1,
                            return_instructions: Arc::clone(&active_instructions),
                            is_lambda: true,
                            scope_depth: self.scopes.len(),
                            module_name: self.module_name.clone()
                        });
                        // We push the captures and the params as seperate scopes
                        // Don't worry, the scope-depth cleanup logic will take them both out!
                        self.scopes.push(lambda.captures);
                        self.scopes.push(Arc::new(parameters));

                        // We set the current ACTIVE instructions as the lambda chunks instructions
                        // Keep in mind that when the lambda is finished, the instructions return to the normal bytecode!
                        active_instructions = definition.chunk.instructions.clone();
                        self.active_instructions = Arc::clone(&active_instructions);
                        ip = 0;

                        continue;
                    }
                    
                    // Calling a user defined task via a module name
                    if let Some(ref target_module_name) = call.target {
                        let task = self.modules.get(target_module_name)
                            .and_then(|module| module.tasks.get(&call.name))
                            .cloned();

                        if let Some(task) = task {
                            self.invoke_task(task, target_module_name, call.argument_count, &mut ip, &mut active_instructions, Vec::new());
                            continue;
                        }

                        // Fallback to Native Module Call if target isn't a user module or task wasn't found
                        let mut control_transferred = false;
                        let native_res = self.invoke_native(
                            call,
                            &mut ip,
                            &mut active_instructions,
                            &mut control_transferred,
                        );

                        if control_transferred {
                            continue;
                        }
                        self.stack.push(native_res);
                        ip += 1;
                        continue;
                    }

                    // Local Task in the same file
                    if let Some(task) = self.task_definitions.get(&call.name).cloned() {
                        self.invoke_task( 
                            task,
                            &self.module_name.to_string(),
                            call.argument_count,
                            &mut ip,
                            &mut active_instructions,
                            Vec::new()
                        );
                        continue;
                    }

                    // 4. Native Unqualified Call Fallback
                    let mut control_transferred = false;
                    let native_res = self.invoke_native(
                        call,
                        &mut ip,
                        &mut active_instructions,
                        &mut control_transferred,
                    );

                    if control_transferred {
                        continue;
                    }
                    self.stack.push(native_res);
                    ip += 1;
                    continue;
                }

                Op::CallSuper(operand) => {
                    // Look up 'this'
                    let Some(Value::ObjectLike(this)) = self.lookup_variable("this").map(|e| e.value.borrow().clone()) else {
                        return Self::runtime_error("'super' can only be used inside an instance task");
                    };
                    // And just get the parent, pop arguments, and invoke!
                    let parent = self.linked_object(operand.module.as_deref(), &operand.object);
                    let mut args: Vec<Value> = (0..operand.argument_count).map(|_| self.stack.pop().unwrap_or(Value::Nil)).collect();
                    args.reverse();
                    // The reciever is still 'this'
                    args.insert(0, Value::ObjectLike(Rc::clone(&this)));
                    // Parent's table, run against THIS instance's fields
                    self.invoke_object_method(&parent.structure, Some(this), &operand.name, args, &mut ip, &mut active_instructions);
                    continue;
                }

                Op::CallNative(call) => {
                    // Tells us if a control transfer occurred (e.g. a coroutine method being called)
                    let mut control_transferred = false;
                    let result = self.invoke_native(call, &mut ip, &mut active_instructions, &mut control_transferred);

                    if control_transferred {
                        continue;
                    }
                    self.stack.push(result);
                }

                /*
                    This is different from CallNative as it allows the native module type function definitions.
                    This is needed as module tasks call upon Rust fns for the actual back-end work.
                    As a result, we need to specify how optional and variadic params work, so this is it!
                */
                Op::CallNativeForward(call) => {
                    // The wrapper's own frame knows what the declared parameters are
                    let proto_parameters = self.call_stack.last()
                        // Get the task info
                        .and_then(|frame| frame.task_info.as_ref())
                        // Map into params
                        .map(|task| task.parameters.clone())
                    ;

                    let parameters = match proto_parameters {
                        Some(p) => p,
                        None => return Self::runtime_error(format!("[IP {:04}] CallNativeForward can only run inside a native task wrapper", ip))
                    };

                    // (value, came from an optional parameter?)
                    let mut forwarded: Vec<(Value, bool)> = Vec::new();

                    for parameter in &parameters {
                        // As simple as PI
                        let proto_value = self.lookup_variable(&parameter.name)
                            .map(|entry| entry.value.borrow().clone())
                        ;

                        let value = match proto_value {
                            Some(v) => v,
                            None => return Self::runtime_error(format!("[IP {:04}] Native wrapper parameter '{}' is not defined", ip, parameter.name))
                        };

                        match &parameter.parameter_kind {
                            CodeParamKind::Required(_) => forwarded.push((value, false)),
                            CodeParamKind::Optional(_) => forwarded.push((value, true)),

                            // Spread the list back out into individual arguments
                            CodeParamKind::Variadic(_) => {
                                let Value::List(list) = value else {
                                    return Self::runtime_error(format!("[IP {:04}] Variadic parameter '{}' should hold a list", ip, parameter.name));
                                };

                                for item in list.borrow().items.iter() {
                                    // Variadics aren't 'optional', they are in fact variadic
                                    // If you want: `https://en.wikipedia.org/wiki/Variadic_function``
                                    forwarded.push((item.clone(), false));
                                }
                            }
                        }
                    }

                    // Trailing optionals that are nil were omitted. That way the native is lied to
                    // and thinks "yeah. don't see any optionals here!"
                    while matches!(forwarded.last(), Some((Value::Nil, true))) {
                        forwarded.pop();
                    }

                    // Otherwise we just as normal get the forwarded call
                    let mut forwarded_call = call.clone();
                    forwarded_call.argument_count = forwarded.len() as u64;

                    // Push vals...
                    for (value, _) in forwarded {
                        self.stack.push(value);
                    }

                    let mut control_transferred = false;
                    // All back to call native!
                    let result = self.invoke_native(&forwarded_call, &mut ip, &mut active_instructions, &mut control_transferred);

                    if control_transferred {
                        continue;
                    }
                    self.stack.push(result);
                }


                /*
                 -------------------
                 ----- JUMPING -----
                 -------------------
                */


                Op::Jump(jump_to) => {
                    ip = *jump_to;
                    continue; // We skip incremembting ip! This goes for the other jumps
                }

                // This checks for the condition before it to check if it can jump or not
                Op::JumpIfFalse(jump_to) => {
                    let condition = self.stack.pop().unwrap_or(Value::Nil);
                    if condition.boolean_state() == Some(false) {
                        ip = *jump_to;
                        continue;
                    }
                }
                
                // Same here!
                Op::JumpIfPossible(jump_to) => {
                    let condition = self.stack.pop().unwrap_or(Value::Nil);

                    let should_jump = match &condition {
                        Value::Possible(possible) => {
                            let possible = possible.borrow();
                            matches!(possible.current, None) // Jump if not resolved
                        }

                        _ => false, // Otherwise meh
                    };

                    if should_jump {
                        ip = *jump_to;
                        continue;
                    }

                    // Else just push the value back for reinspection by JumpIfFalse
                    self.stack.push(condition);
                }


                /*
                 ------------------
                 --- CANCELLING ---
                 ------------------
                */

                
                Op::Return => {
                    // Return with no value
                    self.return_from_task(None, &mut ip, &mut active_instructions);

                    continue; // Continuing prevents the code from advancing the ip further out than it needs to
                }

                Op::ReturnValue => {
                    // This one should have a value trailing it
                    let return_value = self.stack.pop();
                    self.return_from_task(return_value, &mut ip, &mut active_instructions);

                    continue;
                }

                Op::Yield => {
                    // Get it like the returnable value. All Yields return a nil before them if no value is passed through them
                    let yielded_value = self.stack.pop();

                    // Now we check the active (innermost) call frame at the top of the call stack
                    let coroutine_opt = self.call_stack.last().and_then(|frame| frame.coroutine_instance.clone());

                    if let Some(coroutine) = coroutine_opt {
                        self.yield_task(yielded_value, &mut ip, &mut active_instructions, &coroutine);
                        continue;
                    } else {
                        return Self::runtime_error(format!("[IP {:04}] Can only call Yield inside a running coroutine.", ip));
                    }
                }

                Op::Throw(message) => {
                    return Self::runtime_error(format!("{}", message));
                }
            }

            ip += 1; // To next instruction
        }

        Ok(())
    }

    /// Loads the `VirtualMachine` modules with the given modules Hashmap
    pub fn load_program(&mut self, modules: HashMap<String, Bytecode>) {
        self.modules = Arc::new(modules);
    }

    pub fn runtime_error(message: impl Into<String>) -> Result<(), RuntimeError> {
        Err(RuntimeError::new(message))
    }

    /*
     ------------------------
     --- HELPER FUNCTIONS ---
     ------------------------
    */

    /**
    Looks up the VM scopestack from the top for the first variable that matches the given name.
    If no variable is found, None is returned.

    ```
    # use crate::vm::VirtualMachine;
    # use crate::vm::VirtualMachine::lookup_variable;

    let vm = VirtualMachine::new();
    vm.scopes.push("VAR", VariableEntry::new(Value::String("A new variable!"), ..));

    let variable = lookup_variable("VAR")

    if let Some(unwrapped) = variable {
        println!("{}", unwrapped); // "A new variable!"
    }
    ```
     */
    fn lookup_variable(&self, name: &str) -> Option<&VariableEntry> {
        for frame in self.scopes.iter().rev() {
            if let Some(entry) = frame.get(name) {
                return Some(entry);
            }
        }

        None
    }

    /// Finds a direct child of `parent`: either an inline sub member,
    /// or a member of the enum that `parent` references (`Tool $ ToolTypes`).
    /// 
    /// ### Example
    /// ```
    /// # use crate::vm::VirtualMachine;
    /// # let VM = VirtualMachine::new(..);
    /// # let primary = EnumDefinition { .. };
    /// 
    /// // In context of a "Primary" enum being defined
    /// let secondary_enum = EnumMember {
    ///     ..
    ///     sub_members: vec![..]; // Includes a 'Tertiary' sub-member,
    ///     sub_enum_
    /// };
    /// 
    /// let tertiary_enum = VM.find_sub_member(&secondary_enum, "Tertiary").expect("Invalid example format");
    /// 
    /// assert_eq!("Tertiary", tertiary_enum.name);
    /// assert_eq!("Primary.Secondary.Tertiary", tertiary_enum.full_name());
    /// ```
    fn find_sub_member(&self, parent: &EnumMember, name: &str) -> Option<EnumMember> {
        // We just got sub members? Then simply search through the enum's sub-members
        // This looks simple, but I promise it wasn't easy to make
        if let Some(found) = parent.sub_members.iter().find(|m| m.name == name) {
            let mut child = found.clone();
            child.sub_pathing = parent.sub_pathing.clone();
            return Some(child);
        }

        // Derefs the name, seeing if it is defined
        let reference = parent.sub_enum_reference.as_deref()?;
        // Defined in this module at runtime, otherwise search the loaded modules
        let target = self.enums.get(reference)
            .or_else(|| self.modules.values().find_map(|b| b.enums.get(reference)))?;

        let mut child = target.enum_members.iter().find(|m| m.name == name).cloned()?;
        // Update the pathing used to find this
        child.sub_pathing = parent.sub_pathing.clone();
        child.sub_pathing.push((parent.enum_name.clone(), parent.path.clone()));
        Some(child)
    }

    /// Match values together for the `Op::Match`.
    /// 
    /// This is purposely different from `Value::evaluate_equal`, as it specifies
    /// the logic and relationships between Enum members and definitions.\
    /// `Value::evaluate_equal` is otherwise used anyways.
    fn match_value(subject: &Value, case: &Value) -> bool {
        match (subject, case) {
            // `case Direction`: any member of that enum, however deep or whichever reference it came through
            (Value::EnumMember(m), Value::EnumDefinition(def)) =>
                m.enum_name == def.identifier || m.sub_pathing.iter().any(|(e, _)| *e == def.identifier),
            // `case Direction.North`: that member, or anything beneath it
            (Value::EnumMember(m), Value::EnumMember(ancestor)) => m.is_within(ancestor),
            // Everything else is ordinary equality. A pending possible gives Possible here, so it matches nothing
            (s, c) => matches!(s.evaluate_equal(c), Value::Boolean(true)),
        }
    }

    /// Looks up a member's enumerable by walking its path from the named enum definition.
    /// Returns `None` if the enum or any part of the path is unavailable.
    fn enum_member_enumerable(&self, enum_name: &str, path: &[String]) -> Option<i64> {
        let structure = self.enums.get(enum_name)
            .or_else(|| self.modules.values().find_map(|module| module.enums.get(enum_name)))?;
        let (first, rest) = path.split_first()?;
        let mut member = structure.enum_members.iter().find(|member| member.name == *first)?;

        for name in rest {
            member = member.sub_members.iter().find(|member| member.name == *name)?;
        }

        Some(member.enumerable)
    }

    /// Resolves `subject` to the direct member beneath `layer`'s parent on the same enum layer.
    /// This lets nested subjects use their ancestor's enumerable in a range comparison.
    fn enum_member_on_layer(&self, subject: &EnumMember, layer: &EnumMember) -> Option<i64> {
        // Get pathing
        let (_, parent_path) = layer.path.split_last()?;

        let subject_path = if subject.enum_name == layer.enum_name
            && subject.sub_pathing == layer.sub_pathing
        {
            // Same enum and sub-pathing -> copy the subject path
            Some(subject.path.as_slice())
        } else {
            // Otherwise, find which sub-path member is on the same layer as `layer`
            subject.sub_pathing.iter().enumerate().find_map(|(index, (enum_name, path))| {
                (enum_name == &layer.enum_name
                    && subject.sub_pathing[..index] == layer.sub_pathing)
                    .then_some(path.as_slice())
            })
        }?;

        // If the path is not within the parent path or it's smaller than the parent path
        if !subject_path.starts_with(parent_path) || subject_path.len() <= parent_path.len() {
            return None;
        }

        // Great, now we can get the enumerable values
        let member_path = &subject_path[..parent_path.len() + 1];
        self.enum_member_enumerable(&layer.enum_name, member_path)
    }

    /**
    Find if a `subject` is within the given `lo` to `hi` range.

    ```
    assert!(match_range(
        Value::Float(38), Value::Float(25.5), Value::Float(57.95)
    ));
    ```

    ### Enums

    This has special cases for Enum members too, relating the enumerable
    values for that layer of enum members.

    ```
    let val = Value::EnumDefinition(EnumStructure {
        "Difficulty",
        vec![EnumMember {
            "Easy", 0,
            vec![EnumMember {
                "Peaceful", 0, ..
                },
                EnumMember {
                "Tutorial", 1, ..
                },
            ], ..
            },
            EnumMember {
            "Mediocre", 1, ..
            },
            EnumMember {
            "Hard", 2, ..
            },
            EnumMember {
            "Extreme", 3, ..
            },
        ]
    });

    assert!(match_range(Value::EnumMember(val.enum_members[1]), Value::EnumMember(val.enum_members[0]), Value::EnumMember(val.enum_members[3])));
    assert!(match_range(Value::EnumMember(val.enum_members[1]), Value::EnumMember(val.enum_members[1]), Value::EnumMember(val.enum_members[2])));
    ```

    ## Errors

    When `lo` is greater than `hi`

    ```
    // 20 is the lo, and 15 the hi. An error as lo > hi
    let error = match_range(
        Value::Integer(18), Value::Integer(20), Value::Integer(15)
    );
    ```

    This returns a runtime error if a range of enum members, where the lo and hi are
    not on the same layer within the enum. This also prevents these enum members from
    matching even if the enumerable value is the same (*as the layer is not the same*)

    ```
    // Cannot match a range where the lo and hi are on different layers of the enum
    let error = match_range(
        Value::EnumMember(val.enum_members[1]), Value::EnumMember(val.enum_members[0].sub_members[1]), Value::EnumMember(val.enum_members[2])
    )
    ```
    */
    fn match_range(&self, subject: &Value, lo: &Value, hi: &Value) -> Result<bool, RuntimeError> {
        let err = |msg: &str| Err(RuntimeError::new(msg));

        let result = match subject {
            // Although `evaluate_relational` would be useful here, we want to error with invalid range kinds
            Value::Integer(i) => match (lo, hi) {
                (Value::Integer(start), Value::Integer(end)) => if start > end {
                    return err("Lower end in case range is higher than upper end");
                } else { start <= i && i <= end }
                (Value::Float(start), Value::Integer(end)) => if *start > *end as f64 {
                    return err("Lower end in case range is higher than upper end");
                } else { *start <= *i as f64 && i <= end }
                (Value::Integer(start), Value::Float(end)) => if *start as f64 > *end {
                    return err("Lower end in case range is higher than upper end");
                } else { start <= i && *i as f64 <= *end }
                (Value::Float(start), Value::Float(end)) => if start > end {
                    return err("Lower end in case range is higher than upper end");
                } else { *start <= *i as f64 && *i as f64 <= *end }

                _ => { return err("Cannot match an integer with a non-numeric range"); }
            }
            
            Value::Float(f) => match (lo, hi) {
                (Value::Integer(start), Value::Integer(end)) => if start > end {
                    return err("Lower end in case range is higher than upper end");
                } else { *start as f64 <= *f && *f <= *end as f64 }
                (Value::Float(start), Value::Integer(end)) => if *start > *end as f64 {
                    return err("Lower end in case range is higher than upper end");
                } else { start <= f && *f <= *end as f64 }
                (Value::Integer(start), Value::Float(end)) => if *start as f64 > *end {
                    return err("Lower end in case range is higher than upper end");
                } else { *start as f64 <= *f && f <= end }
                (Value::Float(start), Value::Float(end)) => if start > end {
                    return err("Lower end in case range is higher than upper end");
                } else { start <= f && f <= end }

                _ => { return err("Cannot match a float with a non-numeric range"); }
            }

            Value::EnumMember(member) => {
                let (Value::EnumMember(lower_member), Value::EnumMember(higher_member)) = (lo, hi) else {
                    return err("Can only compare an enum member within the range of two other enum members");
                };

                // Helps find if two members are on the same layer or not
                let same_layer = |left: &EnumMember, right: &EnumMember| {
                    let (Some((_, left_parent)), Some((_, right_parent))) =
                        (left.path.split_last(), right.path.split_last())
                    else {
                        return false;
                    };

                    left.enum_name == right.enum_name
                        && left.sub_pathing == right.sub_pathing
                        && left_parent == right_parent
                };

                if !same_layer(lower_member, higher_member) {
                    return err("Enum members in a range must be from the same enum layer");
                }
                if lower_member.enumerable > higher_member.enumerable {
                    return err("Lower end in case range is higher than upper end");
                }

                // NOW we are comparing the enumerables after that
                self.enum_member_on_layer(member, lower_member)
                    .is_some_and(|enumerable| {
                        lower_member.enumerable <= enumerable
                            && enumerable <= higher_member.enumerable
                    })
            }

            _ => false
        };
        Ok(result)
    }

    pub fn eval_comparison(operation: &CompareOp, left: Value, right: Value) -> Value {
        match operation {
            CompareOp::Equal => left.evaluate_equal(&right),
            CompareOp::NotEqual => left.evaluate_not_equal(&right),
            
            CompareOp::Greater | CompareOp::GreaterEqual | CompareOp::Lesser | CompareOp::LesserEqual => left.evaluate_relational(operation, &right)
        }
    }

    pub fn eval_indexing(index: Value, target: Value) -> Value {
        match target {
            Value::List(list_vals) => {
                let list = list_vals.borrow();
                let items = &list.items;

                if let Value::Integer(i) = index {
                    // For indexing -1 (aka the last element)
                    if i == -1 {
                        // No empty lists!
                        if items.len() <= 0 {
                            panic!("Cannot index -1 on an empty list");
                        }

                        // Return safely
                        return items.last().unwrap_or(&Value::Nil).clone();
                    }

                    let item_count = items.len() as i64;

                    // With invalid indexing
                    if i < -1 || i >= item_count {
                        panic!("Indexing was out of reach for the indexed list");
                    }

                    // Get using usize (which Vectors only accept), and also clone to not attain ownership
                    items[i as usize].clone()
                } else {
                    panic!("Can only index a list using integers!");
                }
            }

            Value::String(str) => {
                if let Value::Integer(i) = index {
                    let char_vec: Vec<char> = str.chars().collect();
                    let chars_count = char_vec.len() as i64;

                    // -1 Indexing, aka the last element
                    if i == -1 {
                        // No No empty stringys!
                        if char_vec.is_empty() {
                            panic!("Cannot index -1 on an empty string");
                        }

                        return Value::String(char_vec.last().unwrap().to_string());
                    }

                    // When out of bounds
                    if i < 0 || i >= chars_count {
                        panic!("Indexing out of bounds: index {} on string of length {}", i, chars_count);
                    }

                    // Return as a string
                    Value::String(char_vec[i as usize].to_string())
                } else {
                    panic!("Can only index a string using integers!");
                }
            }

            Value::Dictionary(dictionary) => {
                let dictionary = dictionary.borrow();
                // We (again...) use zip to put the keys and values into nice pairs
                // Oh, and no type checking here btw
                for (key, val) in dictionary.keys.iter().zip(dictionary.values.iter()) {
                    if key == &index {
                        return val.clone(); // Return the exact matching value!
                    }
                }

                // If no key matched, panic with the index value displayed
                panic!("No key '{}' found in indexed dictionary", index);
            }

            _ => panic!("Invalid target type for indexing")
        }
    }

    /// Evaluates an index value on the target, then proceeds to update said index with the given value depending on the operation type given
    pub fn eval_update_indexing(index: Value, mut target: Value,
                                value: Value, operation: UpdateOperation)
                                -> Result<Value, String> {
        match target {
            Value::List(ref list) => {
                let indx_i64 = match index {
                    Value::Integer(i) => i,
                    _ => return Err("Can only index a list using integers!".into()),
                };

                let mut list = list.borrow_mut();
                let len = list.items.len();
                
                // Convert index (allows handling -1 for last element)
                let actual_index = if indx_i64 == -1 {

                    if len == 0 {
                        return Err("Cannot index -1 on an empty list".into());
                    }

                    // Last element
                    len - 1
                }
                else if indx_i64 >= 0 && (indx_i64 as usize) < len {
                    indx_i64 as usize
                }
                else {
                    return Err(format!("Index {} out of bounds for list length {}", indx_i64, len));
                };

                // Now we just do the normal arithmetics...
                let current_val = &list.items[actual_index];

                let new_val = match operation {
                    UpdateOperation::Assign => value,
                    UpdateOperation::Add => Self::add_values(current_val, &value, None),
                    UpdateOperation::Subtract => Self::subtract_values(current_val, &value, None),
                    UpdateOperation::Multiply => Self::multiply_values(current_val, &value, None),
                    UpdateOperation::Divide => Self::divide_values(current_val, &value, None),
                    UpdateOperation::Modulus => Self::modulo_values(current_val, &value, None),
                };

                // Apply update directly, like right now. Like... RIGHT NOW
                list.items[actual_index] = new_val;
                // Drop the borrowed mut val
                drop(list);

                Ok(target)
            }

            Value::String(ref mut str) => {
                // Only allow assignment operator "=", nothin else
                if operation != UpdateOperation::Assign { 
                    return Err(format!("Cannot update a string with invalid operation: {:?}", operation)); 
                }

                // Only allow integer indexing, nothin else
                let i = match index {
                    Value::Integer(idx) => idx,

                    _ => return Err("Can only index a string using integers!".into()),
                };

                // Only allow a character value to replace the string index, nothin else
                let replacement_char = match value {
                    Value::String(ref s) if s.chars().count() == 1 => s.chars().next().unwrap(),

                    _ => return Err("Value assigned to string index must be a single-character String!".into()),
                };

                // Only collect UTF-8 characters... Well that's everything but, nothin else
                let mut chars: Vec<char> = str.chars().collect();
                let char_count = chars.len();

                // Only allow -1 to the length of the string indexing, nothin else
                let actual_index = if i == -1 {
                    // Because we handle -1 indexing first, the 'i >= 0' check is ignored :). Nothin else
                    if char_count == 0 {
                        return Err("Cannot index -1 on an empty string".into());
                    }

                    char_count - 1
                } else if i >= 0 && (i as usize) < char_count {

                    i as usize
                } else {

                    return Err(format!("Index {} out of bounds for string of character length {}", i, char_count));
                };

                // Update the character as it is mutable, nothin else
                chars[actual_index] = replacement_char;

                // Rust strings are immutable bytes, so we have to do all this just to finally
                // Reconstruct the string using the updated chars list. Nothin else.
                *str = chars.into_iter().collect();

                Ok(target)
            }

            Value::Dictionary(ref dictionary) => {
                let mut dictionary = dictionary.borrow_mut();
                // To shorten the process, we just go straight to finding the dictionary key instead of type matching
                // Find the value corresponding to the dictionary key
                let value_index = dictionary.keys.iter().position(|key| key == &index)
                    .ok_or_else(|| format!("No key '{}' found in indexed dictionary", index))?;

                let current_val = &dictionary.values[value_index];

                // Blah Blah Blah...
                let new_val = match operation {
                    UpdateOperation::Assign => value,
                    UpdateOperation::Add => Self::add_values(current_val, &value, None),
                    UpdateOperation::Subtract => Self::subtract_values(current_val, &value, None),
                    UpdateOperation::Multiply => Self::multiply_values(current_val, &value, None),
                    UpdateOperation::Divide => Self::divide_values(current_val, &value, None),
                    UpdateOperation::Modulus => Self::modulo_values(current_val, &value, None),
                };

                dictionary.values[value_index] = new_val;
                drop(dictionary);

                Ok(target)
            }

            _ => Err("Target is not indexable!".into()),
        }
    }

    /// Updates a variable entry using it's name, with the value given.
    /// This searches through all the scopes starting from the global scope.
    pub fn update_variable_value(&mut self , name: String, value: Value) {
        let mut changed_binding = None;
        for scope in self.scopes.iter_mut().rev() {
            let mutable_scope = Arc::make_mut(scope);

            if let Some(entry) = mutable_scope.get_mut(&name) {
                // Perform type checking compatibility
                if let Some(ensurable) = &entry.max_type {
                    Self::ensure_compatibility(ensurable, &value);
                }

                // Fixed variable check here!
                if entry.modifiers.fixed {
                    panic!("Cannot modify a fixed variable")
                }

                // We of course update the binding to whatever we are updating with
                *entry.value.borrow_mut() = value;
                changed_binding = Some(Rc::as_ptr(&entry.value) as usize);
                break;
            }
        }

        // Now we notify! Unless the binding was not defined, meaning no value was updated!
        let Some(binding_id) = changed_binding else {
            panic!("Variable of name '{name}' was not defined!");
        };
        self.notify_dependency(DependencyKey::Binding(binding_id));
    }
    
    /// Finds a static scope, *or* creates a new one if not already existing, for an [`ObjectStructure`].
    /// The key of a static scope entry is formatted as `definition.module_name`.`definition.identifier`.
    /// The static scope map created for a new definition's scope is filled with new `VariableEntry`s of the
    /// `FieldInfo`s of the objects fields, if they are **static**
    fn static_scope(&mut self, definition: &ObjectLikeStructure) -> Arc<HashMap<String, VariableEntry>> {
        let key = format!("{}.{}", definition.module_name, definition.identifier);
        self.static_scopes.entry(key).or_insert_with(|| {
            let mut entries = HashMap::new();
            // In each field, if it is a static field then insert into the entries hashmap
            for field in definition.fields.iter().filter(|f| f.is_static) {
                let value = field.static_value.as_ref().map(Value::from_const).unwrap_or(Value::Nil);
                entries.insert(field.name.clone(),
                    // No resort!
                    VariableEntry::new(value, field.modifiers, field.max_type.clone(), None));
            }
            // Our new entries!
            Arc::new(entries)
        }).clone()
    }

    /// Begins construction of an object/struct using the operand, and taking control of the `ip` and `active` instructions.
    /// 
    /// This calls upon the construction like a task in order to initialise compiled fields. Static fields are taken from the
    /// structure's own static scope (see `self.static_scopes`). Finally, a scope is pushed for the fields, and a `Construction`
    /// is pushed with a `LinkedObject` of the object and it's module name.
    fn begin_construction(&mut self, operand: &ConstructOperand, ip: &mut usize, active: &mut Arc<Vec<Op>>) {
        let linked = self.linked_object(operand.module.as_deref(), &operand.object);
        let instance = Value::new_object_like(ObjectLikeInstance {
            definition: Arc::clone(&linked),
            fields: Arc::default()
        });
        let Value::ObjectLike(instance) = instance else { unreachable!("new_object_like() creates an object instance") };
        let task = TaskInfo { entry_point: linked.structure.initialiser_entry,
                            parameters: linked.structure.parameters.clone(), return_type: None };
        let statics = self.static_scope(&linked.structure);
        // The really nice part: 'this' is initialised already!
        let entries = [(
            "this".to_owned(),
            VariableEntry::new(
                Value::ObjectLike(Rc::clone(&instance)),
                Modifiers { fixed: true, ..Modifiers::e_new() },
                None,
                None,
            )
        )];
        let this_scope = Arc::new(HashMap::from(entries));
        self.invoke_task(
            task,
            &linked.structure.module_name,
            operand.argument_count,
            ip,
            active,
            vec![statics, this_scope],
        );
        // The fields scope, innermost
        self.scopes.push(Arc::new(HashMap::new()));
        self.constructions.push(Construction { linked, instance });
    }

    /// Creates an `Arc<LinkedObject>` from the given module name and object name. The new linked object,
    /// along with a linked object of it's parent if `Some(...)` is returned.
    /// 
    /// If the module name is omitted as `None`, the *current* module name is substituted instead.
    /// If a linked object of the module and object name already exists, it's immediately returned.
    /// 
    /// If not, a new `LinkedObject` is created and inserted in instead. The methods ~only~ and fields
    /// that are shared by this object and it's *possible* parent instead resort to the child object's
    /// properties, as override handling **should** have been done in the `Compiler`.
    fn linked_object(&mut self, module: Option<&str>, obj_name: &String) -> Arc<LinkedObject> {
        let module = module.unwrap_or(&self.module_name).to_owned();
        let key = format!("{module}.{obj_name}");
        // From the key, find the linked object
        if let Some(found) = self.linked.get(&key).cloned() {
            return Arc::clone(&found);
        }

        // Get the structure
        let structure = Arc::new(self.modules.get(&module)
            .and_then(|m| m.objects.get(obj_name).cloned()).unwrap_or_else(|| panic!("No object-like '{obj_name}' in '{module}'"))
        );
        // Get fields and methods from the parent
        let (mut fields, mut methods) = match &structure.parent {
            Some(p) => {
                let parent = self.linked_object(p.module.as_deref().or(Some(module.as_str())), &p.name);
                (parent.fields.clone(), parent.methods.clone())
            }
            None => (Vec::new(), Vec::new()),
        };
        // Extend all, except overrides which are blown
        fields.retain(|(_, f)| !structure.fields.iter().any(|own| own.name == f.name));
        methods.retain(|(_, m)| !structure.methods.iter().any(|own| own.name == m.name));
        fields.extend(structure.fields.iter().map(|f| (Arc::clone(&structure), f.clone())));
        methods.extend(structure.methods.iter().map(|m| (Arc::clone(&structure), m.clone())));

        // Create the link, and insert it in!
        let linked = Arc::new(LinkedObject { structure, fields, methods });
        self.linked.insert(key, Arc::clone(&linked));
        linked
    }

    /// Calls a lambda upon arguments (a vector of values).
    /// This runs the lambda on each argument individually
    pub fn call_lambda(&mut self, lambda: &RuntimeLambda, args: Vec<Value>) -> Value {
        let definition = &lambda.definition;

        // Argument Check!
        if args.len() as u64 != definition.arity {
            panic!("Lambda {} expects {} arguments, got {}", definition.id, definition.arity, args.len());
        }

        // This is the same logic you will see in the lambda section of "Call"
        let parameter_names = if definition.parameters.len() == args.len() {
            definition.parameters.clone()
        }
        else {
            panic!("Lambda {} must provide parameter names for its arity", definition.id);
        };

        if parameter_names.len() != args.len() {
            panic!("Could not determine parameter names for lambda {}", definition.id);
        }

        // Allocate a hashmap for all the params
        let mut parameters = HashMap::with_capacity(args.len());
        for (param, value) in parameter_names.into_iter().zip(args) {
            parameters.insert(
                param.name,
                VariableEntry::new(
                    value.copy_on_store(),
                    Modifiers::e_new(),
                    None,
                    None
                )
            );
        }

        // Get the instructions to run, along with the scope depth and return ip
        let instructions = Arc::clone(&definition.chunk.instructions);
        let return_ip = instructions.len(); // This is valid as when the instructions end, it will return to where the instructions first started from
        let scope_depth = self.scopes.len();

        // Create a new callframe...
        self.call_stack.push(CallFrame::new(
            None,
            None,
            return_ip,
            Arc::clone(&instructions),
            true,
            scope_depth,
            self.module_name.clone()
        ));

        // Push into the scopes the captured vars and params
        self.scopes.push(Arc::clone(&lambda.captures));
        self.scopes.push(Arc::new(parameters));

        // Create a new bytecode chunk we can run
        let nested_bytecode = Bytecode {
            instructions: Arc::clone(&instructions),
            tasks: Arc::clone(&self.task_definitions),
            objects: Arc::clone(&self.objects),
            coroutines: Arc::default(),
            enums: Arc::clone(&self.enums)
        };
        // Set prev instructions to the current active instructions!
        let previous_active_instructions = Arc::clone(&self.active_instructions);
        // Run it (btw no print completion so that the 'Execution complete' print statement doesn't run)
        self.run(self.module_name.clone(), nested_bytecode);
        // And now we reassign the previous active instructions back :)
        self.active_instructions = previous_active_instructions;

        // Pop the final Nil value returned
        self.stack.pop().unwrap_or(Value::Nil)
    }

    /// Attaches a possible condition upon the `PossibleHandle` via the `RuntimeLambda`.
    /// This also evaluates the possible immediately, so it may be instantaneously fixed to a value.
    pub fn attach_possible_condition(&mut self, possible: &PossibleHandle, condition: &RuntimeLambda) {
        {
            // Placing in this block lets 'signal' drop before running evaluate_possible
            let mut signal = possible.borrow_mut();
            signal.current = None;
            signal.condition = Some(condition.clone());
        }
        self.evaluate_possible(possible);
    }

    /// Inserts a dependency into the `Virtual Machine`'s `dependency_collector`, 
    /// allowing the dependency to be tracked.
    fn track_dependency(&mut self, dependency: DependencyKey) {
        if let Some(collector) = &self.dependency_collector {
            collector.borrow_mut().insert(dependency);
        }
    }

    /// Removes a dependency by first checking for the subscribers within `dependency_subscribers` that have been evaluated, 
    /// removing only those from the dependency in the process.
    fn remove_possible_subscriptions(&mut self, possible: &PossibleHandle, dependencies: &HashSet<DependencyKey>) {
        for dependency in dependencies {
            if let Some(subscribers) = self.dependency_subscribers.get_mut(dependency) {
                subscribers.retain(|subscriber| {
                    // For each subscriber, attempt to get their Rc reference, and then deduce if it is not the possible handle we are looking for
                    subscriber.upgrade().is_some_and(|candidate| !Rc::ptr_eq(&candidate, possible))
                });
            }
        }
    }

    /**
    Evaluate a possible value, setting it as true or false if it's assigned condition has been updated.
    If a possible has no condition attached, it is automatically removed from the evaluation list.
    The possible value is evaluated via calling the condition lambda it is attached with.
    Keep in mind that once evaluated, the possible still continues to track dependencies.

    ```
    let possibility: Value = Value::new_possible();
    let mut x: i64 = 3;
    let condition: Value = Value::Lambda(/* Condition inside is x > 5 */);

    Self::attach_possible_condition(possibility, condition);

    let eval: bool = possibility.borrow().current.unwrap();

    assert_eq!(eval, false);
    x = 6;
    assert_eq!(eval, true);

    // In order to stop evaluation, use our freeze method
    Self::freeze_possible(possibility);
    x = 3;
    // The possible no longer changes and reacts to the condition lambda
    assert_eq!(eval, true);
    ```
    */
    fn evaluate_possible(&mut self, possible: &PossibleHandle) {
        let possible_id = Rc::as_ptr(possible) as usize;
        if !self.evaluating_possible.insert(possible_id) {
            // Woah! Can't have possibles depending on themselves or eachother only, no? That'd be crazy
            panic!("Reactive Possible dependency cycle detected");
        }

        // Get the condition
        let condition = {
            let signal = possible.borrow();
            signal.condition.clone()
        };

        // No condition attached? Then we can't evaluate it!
        let Some(condition) = condition else {
            self.evaluating_possible.remove(&possible_id);
            return;
        };

        // This creates a collector, replaces the old collector with it, calls the lambda (to evaluate)
        let collector = Rc::new(RefCell::new(HashSet::new()));
        let previous_collector = self.dependency_collector.replace(Rc::clone(&collector));
        let result = self.call_lambda(&condition, vec![]);
        // Then resets the current dependency collector with the old one!
        self.dependency_collector = previous_collector;
        let dependencies = collector.borrow().clone();

        match result {
            // Got a bool? Now we can update!
            Value::Boolean(value) => {
                // Remove subscribers. Sorry, we like unsubscribing to Possible's channel here
                {
                    // Update the signal to now be finished
                    let mut signal = possible.borrow_mut();
                    signal.current = Some(value);
                }

                // Resubscribe here!
                let subscriber = Rc::downgrade(possible);
                for dependency in dependencies {
                    self.dependency_subscribers.entry(dependency).or_default().push(subscriber.clone());
                }

                // No longer being evaluated, and also notify dependency, for any other possibles attached to this one!
                self.evaluating_possible.remove(&possible_id);
                self.notify_dependency(DependencyKey::Possible(possible_id));
            }

            // If it's a pending possible
            value if value.is_pending_possible() => {
                {
                    let mut signal = possible.borrow_mut();
                    signal.current = None;
                    signal.dependencies = dependencies.clone();
                }
                let subscriber = Rc::downgrade(possible);

                for dependency in dependencies {
                    self.dependency_subscribers.entry(dependency).or_default().push(subscriber.clone());
                }

                self.evaluating_possible.remove(&possible_id);
            }

            // MUST be a boolean lambda
            _ => {
                self.evaluating_possible.remove(&possible_id);
                panic!("A Possible condition lambda must return Boolean or Possible");
            }
        }
    }

    /// Notifies within `dependency_subscribers` to only retain subscribers that still contain their signal, removing the frozen in the process.
    /// This then calls on each subscriber to be reevaluated.
    fn notify_dependency(&mut self, dependency: DependencyKey) {
        let subscribers = self.dependency_subscribers.get_mut(&dependency).map(|subscribers| {
            let mut active = Vec::new();
            subscribers.retain(|subscriber| {
                if let Some(possible) = subscriber.upgrade() {
                    active.push(possible);
                    true
                } else {
                    false
                }
            });
            active
        }).unwrap_or_default();

        for possible in subscribers {
            self.evaluate_possible(&possible);
        }
    }

    /// This simply applies iterable logic into `notify_dependency`
    pub fn notify_collection_changed(&mut self, collection: &Value) {
        match collection {
            Value::List(list) => self.notify_dependency(DependencyKey::List(Rc::as_ptr(list) as usize)),
            Value::Dictionary(dictionary) => self.notify_dependency(DependencyKey::Dictionary(Rc::as_ptr(dictionary) as usize)),

            _ => {}
        }
    }

    /// Freezes a possible handle, preventing the possible from reevaluating itself, and ensuring it's no longer subscribed to dependencies.
    pub fn freeze_possible(&mut self, possible: &PossibleHandle) {
        // Clone to not hold the borrow on 'possible'
        let old_dependencies = &possible.borrow().dependencies.clone();

        // Now we clear out the dependencies, subscription and condition
        self.remove_possible_subscriptions(possible, old_dependencies);
        {
            let mut possible = possible.borrow_mut();
            possible.condition = None;
            possible.dependencies.clear();
            // If possible is frozen whilst still possible, err!
            if let None = possible.current {
                panic!("Cannot freeze a possible value whilst it is still unevaluated!")
            }
        }
        let possible_id = Rc::as_ptr(possible) as usize;
        self.evaluating_possible.remove(&possible_id);
    }


    /*
        -----------------------------------
        --- HELPER ARITHMETIC FUNCTIONS ---
        -----------------------------------
    */

    /**
        Adds two Values together. Values in this context is from `crate::vm::Value`.
        This function also incorporates string concatenation as well.
        # Examples

        ```
        # use crate::vm::Value;
        # use crate::vm::VirtualMachine::add_values;

        let integer = Value::Integer(5);
        let float = Value::Float(6.34);

        let added = add_values(integer, float);

        assert_eq!(Value::Float(11.34), added);
        ```

        The ip (Instruction Pointer) is not necessary, but gives more information on the traceback to an error.
        The same logic goes for the other arithmetic helpers. However they do not incorporate string concatenation in any way.
    */
    pub fn add_values(left: &Value, right: &Value, ip: Option<Value>) -> Value {
        match (left, right) {
            // Integer and Float adding
            // With floats and integers, integers are promoted to floats
            (Value::Integer(a), Value::Integer(b)) => {
                Value::Integer(a + b)
            }
            (Value::Float(a), Value::Float(b)) => {
                Value::Float(a + b)
            }
            (Value::Float(a), Value::Integer(b)) => {
                Value::Float(a + *b as f64)
            }
            (Value::Integer(a), Value::Float(b)) => {
                Value::Float(*a as f64 + b)
            }

            // 2. String Concatenation: If either side is a String, convert both using Display
            (left_val, right_val) if matches!(left_val, Value::String(_)) || matches!(right_val, Value::String(_)) => {
                let result = format!("{}{}", left_val, right_val);
                Value::String(result)
            }

            (left_val, right_val) => {
                panic!(
                    "[IP {:04}] Cannot perform '+' operation between {:?} and {:?}",
                    ip.unwrap_or(Value::String(String::from("Unknown"))), left_val, right_val
                )
            }
        }
    }
    
    pub fn subtract_values(left: &Value, right: &Value, ip: Option<Value>) -> Value {
        match (left, right) {
            (Value::Integer(a), Value::Integer(b)) => {
                Value::Integer(a - b)
            }
            (Value::Float(a), Value::Float(b)) => {
                Value::Float(a - b)
            }
            (Value::Float(a), Value::Integer(b)) => {
                Value::Float(a - *b as f64)
            }
            (Value::Integer(a), Value::Float(b)) => {
                Value::Float(*a as f64 - b)
            }

            (left_val, right_val) => {
                panic!(
                    "[IP {:04}] Cannot perform '-' operation between {:?} and {:?}",
                    ip.unwrap_or(Value::String(String::from("Unknown"))), left_val, right_val
                )
            }
        }
    }
    
    pub fn multiply_values(left: &Value, right: &Value, ip: Option<Value>) -> Value {
        match (left, right) {
            (Value::Integer(a), Value::Integer(b)) => {
                Value::Integer(a * b)
            }
            (Value::Float(a), Value::Float(b)) => {
                Value::Float(a * b)
            }
            (Value::Float(a), Value::Integer(b)) => {
                Value::Float(a * *b as f64)
            }
            (Value::Integer(a), Value::Float(b)) => {
                Value::Float(*a as f64 * b)
            }

            (left_val, right_val) => {
                panic!(
                    "[IP {:04}] Cannot perform '*' operation between {:?} and {:?}",
                    ip.unwrap_or(Value::String(String::from("Unknown"))), left_val, right_val
                )
            }
        }
    }
    
    pub fn divide_values(left: &Value, right: &Value, ip: Option<Value>) -> Value {
        match (left, right) {
            (Value::Integer(a), Value::Integer(b)) => {
                Value::Integer(a / b)
            }
            (Value::Float(a), Value::Float(b)) => {
                Value::Float(a / b)
            }
            (Value::Float(a), Value::Integer(b)) => {
                Value::Float(a / *b as f64)
            }
            (Value::Integer(a), Value::Float(b)) => {
                Value::Float(*a as f64 / b)
            }

            (left_val, right_val) => {
                panic!(
                    "[IP {:04}] Cannot perform '/' operation between {:?} and {:?}",
                    ip.unwrap_or(Value::String(String::from("Unknown"))), left_val, right_val
                )
            }
        }
    }
    
    pub fn modulo_values(left: &Value, right: &Value, ip: Option<Value>) -> Value {
        match (left, right) {
            (Value::Integer(a), Value::Integer(b)) => {
                Value::Integer(a % b)
            }
            (Value::Float(a), Value::Float(b)) => {
                Value::Float(a % b)
            }
            (Value::Float(a), Value::Integer(b)) => {
                Value::Float(a % *b as f64)
            }
            (Value::Integer(a), Value::Float(b)) => {
                Value::Float(*a as f64 % b)
            }

            (left_val, right_val) => {
                panic!(
                    "[IP {:04}] Cannot perform '%' operation between {:?} and {:?}",
                    ip.unwrap_or(Value::String(String::from("Unknown"))), left_val, right_val
                )
            }
        }
    }


    /*
        --------------------------------
        ----- RETURNING / YIELDING -----
        --------------------------------
    */

    /// Returns from the task it is within, exitting all scopes the task has gone through in the process.
    /// This may also return a value to whatever it is assigning to
    pub fn return_from_task(&mut self, return_value: Option<Value>, ip: &mut usize, instructions: &mut Arc<Vec<Op>>) {
        if self.call_stack.len() <= 0 {
            panic!("Return can only be used in a valid task");
        }

        // Get the current call by popping, which essentially stops the task
        if let Some(frame) = self.call_stack.pop() {
            let returnable = return_value.unwrap_or(Value::Nil);
            
            // Ensure typing
            if let Some(coroutine) = &frame.coroutine_instance {
                if let Some(ensurable) = &coroutine.borrow().return_type {
                    Self::ensure_compatibility(ensurable, &returnable);
                }
            }
            // Same for a task
            else if let Some(task_info) = &frame.task_info {
                // If the typing is None, that means we don't expect any explicit typing!
                if let Some(ensurable) = &task_info.return_type {
                    Self::ensure_compatibility(ensurable, &returnable);
                } else if task_info.return_type != None {
                    panic!("Unknown error occured when matching the CallFrame {:#?}'s instance return type to the return value of {:#?}", frame, returnable);
                }
            }
            else if !frame.is_lambda {
                panic!("Unknown error occured when matching the CallFrame {:#?}'s instance return type to the return value of {:#?}", frame, returnable);
            }

            /*
                This while loop essentially exits out of ALL the scopes within the task.
                So even if the task was returning inside an if statement or yada yada...
                It still ends up going all the way back to the initial scope where the task was called!
            */
            while self.scopes.len() > frame.scope_depth {
                // Removes the very last scope
                self.scopes.pop();
            }

            // If it's a coroutine, simply reset!
            if let Some(coroutine) = &frame.coroutine_instance {
                let mut coroutine = coroutine.borrow_mut();
                coroutine.cancel();
                coroutine.instruction_point = coroutine.entry_point;
                coroutine.saved_scopes = None;
            }

            *ip = frame.return_ip;
            *instructions = frame.return_instructions;
            self.active_instructions = Arc::clone(instructions);
            if let Some(caller_bytecode) = self.modules.get(&frame.module_name) {
                self.task_definitions = Arc::clone(&caller_bytecode.tasks);
            }

            // Restore the module
            self.module_name = frame.module_name.clone();

            // Push 'nothing' onto the stack
            self.stack.push(returnable);

        }
    }

    /// Yields a coroutine, pausing the coroutine where it is and optionally bringing a value back as well
    pub fn yield_task(&mut self, yielded_value: Option<Value>, ip: &mut usize, instructions: &mut Arc<Vec<Op>>, coroutine: &CoroutineHandle) {
        if self.call_stack.len() <= 0 {
            panic!("Can only yield a value within a coroutine");
        }

        if let Some(frame) = self.call_stack.pop() {
            let mut coroutine_state = coroutine.borrow_mut();
            coroutine_state.instruction_point = (*ip + 1) as u64;
            coroutine_state.pause();

            if !self.scopes.is_empty() {
                // The scope where the coroutine can be reentered from (the beginning scope)
                let coroutine_reenterable = self.scopes.len().saturating_sub(frame.scope_depth);

                // The slice ranges for the saved scopes. It's actually basic maths when you look at it
                let start = frame.scope_depth;
                let end = start + coroutine_reenterable;

                // This just get's an iteration of the scopes we need
                let iterated = self.scopes[start..end]
                                    .iter().cloned();

                // And collects them into a nice vector
                let collected = iterated.collect();
                
                // Wrap in 'Some' as it is an Option
                coroutine_state.saved_scopes = Some(collected);
            }

            let yielded_unwrapped = yielded_value.unwrap_or(Value::Nil);

            drop(coroutine_state);

            if let Some(co_inst) = frame.coroutine_instance && let Some(ensurable) = &co_inst.borrow().return_type {
                Self::ensure_compatibility(ensurable, &yielded_unwrapped);
            }

            // Alike tasks logic
            while self.scopes.len() > frame.scope_depth {
                self.scopes.pop();
            }

            *ip = frame.return_ip;
            *instructions = frame.return_instructions;
            self.active_instructions = Arc::clone(instructions);

            self.stack.push(yielded_unwrapped);
        }
    }

    /// Invokes an object method. The object definition is always required, and it's active instructions
    /// and `ip` are specifically for being passed into `invoke_task` as arguments.
    /// 
    /// The instance can be `None`, where it indicates a static method being called upon using the object
    /// definition.
    fn invoke_object_method(&mut self, definition: &Arc<ObjectLikeStructure>, instance: Option<ObjectLikeHandle>,
                            name: &str, mut args: Vec<Value>, ip: &mut usize, active: &mut Arc<Vec<Op>>)
    {
        // the receiver (Player, or the instance)
        args.remove(0);
        let is_static = instance.is_none();
        let method = definition.methods.iter().find(|m| m.name == name && m.is_static == is_static)
            .unwrap_or_else(|| panic!("'{}' has no {} task '{name}'", definition.identifier,
                // Nicely put that type of task here
                if is_static { "static" } else { "instance" })
            );
        let MemberTask::Function(func) = &method.task else { panic!("Unsupported task member") };

        // [`statics`] for every call, then [`this`][`fields`] for instance calls. The params come last
        let mut extra = vec![self.static_scope(definition)];
        if let Some(handle) = &instance {
            // VERY IMPORTANT NOTE!!!
            // Since 'this' is pushed into the current method's scopes, and binded as the object instance
            // 'this' bare alone already references the instance as a result!
            extra.push(Arc::new(HashMap::from([(String::from("this"), VariableEntry::new(
                Value::ObjectLike(Rc::clone(handle)), Modifiers { fixed: true, ..Modifiers::e_new() }, Some(MaxType::ObjectType(handle.borrow().definition.structure.identifier.clone())), None))])));
            extra.push(Arc::clone(&handle.borrow().fields));
        }
        let argument_count = args.len() as u64;
        // invoke_task will pop the args for us
        self.stack.extend(args);
        self.invoke_task(func.clone(), &definition.module_name, argument_count, ip, active, extra);
    }

    /// Attempts to invoke a native task from the native registries
    pub fn invoke_native(&mut self, call: &TaskCallOperand, ip: &mut usize,
                          active_instr: &mut Arc<Vec<Op>>,
                          control_transferred: &mut bool)
                          -> Value {
        // Get all the args from popping off the stack

        let mut args = Vec::new();
        for _ in 0..call.argument_count {
            if let Some(val) = self.stack.pop() {
                args.push(val);
            }
        }
        args.reverse();

        // Catch Objects here. This MUST come before type inference to
        // prevent the native registry from getting involved
        if call.target.is_none() && call.has_instance_receiver {
            match args.first() {
                Some(Value::ObjectDefinition(definition)) => {
                    let definition = Arc::clone(definition);
                    self.invoke_object_method(&definition, None, &call.name, args, ip, active_instr);
                    *control_transferred = true;
                    return Value::Nil;
                }
                Some(Value::ObjectLike(handle)) => {
                    let handle = Rc::clone(handle);
                    // Fields first (e.g. `player.health`). Fields and tasks share one namespace, so this is unambiguous
                    let field = handle.borrow().fields.get(&call.name).cloned();
                    if let Some(entry) = field {
                        if call.argument_count != 1 { panic!("'{}' is a field, not a task", call.name); }
                        // Yes! Possible bindings RETURN!
                        self.track_dependency(DependencyKey::Binding(Rc::as_ptr(&entry.value) as usize));

                        return entry.value.borrow().clone();
                    }

                    // Strong note: During initialiser tasks, the fields are built from the ground up.
                    // HOWEVER, Tasks are already omni-connected to the object instance, thus they can
                    // always be called.
                    let definition = Arc::clone(&handle.borrow().definition);
                    self.invoke_object_method(&definition.structure, Some(handle), &call.name, args, ip, active_instr);

                    *control_transferred = true;
                    return Value::Nil;
                }
                _ => {}
            }
        }

        let mut target_type = call.target.clone();

        // If the targetted type was not resolved, instead look at the type of the first argument (i.e. it is always the 'self' value)
        // Oh, and btw, ONLY infer target type if this was explicitly invoked via dot syntax (member access)!
        if target_type.is_none() && call.has_instance_receiver && args.len() > 0 && args[0] != Value::Nil {
            target_type = args[0].get_runtime_typename();
        }

        // Creating binding to not drop value whilst in use
        let binding = target_type.unwrap_or(String::new());

        // Convert to Option<&str>, None if empty binding
        let target_astr: Option<&str> =
            if binding.is_empty() { None }
            else { Some(binding.as_str()) };

        // Own the task before invoking it, since invocation mutably borrows the VM while the registry lookup otherwise holds an immutable borrow of it.
        if let Some(task) = self.native_registry.attempt_get_task(target_astr, &call.name).cloned() {
            if call.is_property_accessor {
                panic!("Cannot access native task '{}' as a property", call.name);
            }

            // Copy data out of the registry before mutably borrowing the VM.
            // Check arg vs param count is done inside invoke() for us, and so is param type checking!

            let result = task.invoke(self, args);

            return result;
        }

        if let Some(prop) = self.native_registry.attempt_get_property(target_astr, &call.name).cloned() {
            if !call.is_property_accessor {
                panic!("Cannot access native property '{}' as a task", call.name);
            }

            // Check if it's a static module we are addressing
            let is_static = self.native_registry.is_static_module(target_astr.unwrap_or("").to_string());

            // Static properties expect 0 arguments; instance properties expect 1 ('self')
            let expected_args = if is_static { 0 } else { 1 };

            if call.argument_count != expected_args {
                panic!(
                    "Native property '{}' requires {} argument(s), but received {} arguments",
                    prop.name, expected_args, call.argument_count
                );
            }

            let return_type = prop.return_type.clone();

            // Pass in the self argument
            // For static modules, we pass in Nil to represent nothing (we need nothing for it!)
            let self_val = if is_static { Value::Nil } else { args[0].clone() };
            let result = prop.get(self, self_val);

            Self::ensure_compatibility(return_type.as_ref().unwrap_or(&MaxType::NoType), &result);

            return result;
        }

        if let Some(targettable) = target_astr {
            // We specifically target coroutines here!
            if targettable == "CoroutineType" {
                if call.argument_count != 1 {
                    panic!("Coroutine instance tasks only require a 'self' parameter, which is automatically inputted");
                }
                if call.is_property_accessor {
                    panic!("Coroutine instances have no properties");
                }

                let coroutine = match &args[0] {
                    Value::Coroutine(co) => Rc::clone(co),

                    _ => panic!("Expected 'self' argument for a coroutine method call to be a coroutine instance")
                };

                self.execute_coroutine_task(&coroutine, &call.name, ip, active_instr, control_transferred);
                return Value::Nil;
            }
            else if targettable.starts_with("EnumType") {
                let enum_def = match &args[0] {
                    e @ Value::EnumDefinition(_) => e,

                    _ => panic!("Expected 'self' argumemt for an enum definition method call to be an enum definition")
                };
                let args_needed = self.get_enum_def_method_info(&call.name);
                if args.len() != args_needed.0.len() + 1 {
                    panic!("Enum definition method '{}' expected {} arguments, but got {} instead", call.name, args_needed.0.len() + 1, args.len())
                }

                let mut final_arguments: Vec<&Value> = vec![enum_def];
                for i in 0..args_needed.0.len() {
                    let type_needed = &args_needed.0[i];
                    // i + 1 since we have to skip the enum definition argument
                    let argument = &args[i + 1];
                    VirtualMachine::ensure_compatibility(type_needed, argument);
                    final_arguments.push(argument);
                }

                // Check!
                if args_needed.1 != call.is_property_accessor {
                    panic!("Invalid enum definition method; Method '{}' {} a property, but the accessor {}",
                        call.name,
                        if args_needed.1 { "is" } else { "is not" },
                        if call.is_property_accessor { "is" } else { "is not" }
                    );
                }

                return self.invoke_enum_def_task(final_arguments, &call.name);
            }
            else if targettable.starts_with("EnumMemberType") {
                // This section just a copy of the Enum Definition part,
                // but for enum members instead
                let enum_def = match &args[0] {
                    e @ Value::EnumMember(_) => e,

                    _ => panic!("Expected 'self' argumemt for an enum member method call to be an enum member")
                };
                let args_needed = self.get_enum_member_method_info(&call.name);
                if args.len() != args_needed.0.len() + 1 {
                    panic!("Enum member method '{}' expected {} arguments, but got {} instead", call.name, args_needed.0.len() + 1, args.len())
                }

                let mut final_arguments: Vec<&Value> = vec![enum_def];
                for i in 0..args_needed.0.len() {
                    let type_needed = &args_needed.0[i];
                    let argument = &args[i + 1];
                    VirtualMachine::ensure_compatibility(type_needed, argument);
                    final_arguments.push(argument);
                }

                if args_needed.1 != call.is_property_accessor {
                    panic!("Invalid enum member accessing; Method '{}' {} a property, but the accessor {}",
                        call.name,
                        if args_needed.1 { "is" } else { "is not" },
                        if call.is_property_accessor { "is" } else { "is not" }
                    );
                }

                return self.invoke_enum_member_task(final_arguments, &call.name);
            }
        }

        panic!("Native member '{}.{}' was not found.", target_astr.unwrap_or(""), call.name);
    }

    /// Executes a coroutine task based on the given name. Coroutine tasks are able to change the
    /// control flow and instructions of the VM.
    /// 
    /// Note that unlike the other native callers on specific types; This intakes an
    /// `ip` (*instruction pointer*), `active_instr`, and the `control_transferred` boolean.
    pub fn execute_coroutine_task(&mut self, coroutine: &CoroutineHandle, method: &str, ip: &mut usize,
                                    active_instr: &mut Arc<Vec<Op>>, control_transferred: &mut bool)
    {
        match method {
            "run" | "pause" | "cancel" | "terminate" => self.invoke_coroutine(coroutine, method, ip, active_instr, control_transferred),

            _ => panic!("Invalid coroutine method given, of name: {}", method)
        }
    }

    pub fn invoke_enum_def_task(&mut self, arguments: Vec<&Value>, method: &str) -> Value {
        match method {
            "memberNames" => {
                let [Value::EnumDefinition(enum_def)] = arguments.as_slice() else {
                    panic!("Enum definition property 'memberNames' expects only a 'self' argument");
                };

                // Note that this only grabs the *first* layer member names
                let members = &enum_def.enum_members;
                let items: Vec<Value> = members.iter().map(|mem| Value::String(mem.name.clone())).collect();
                let new_list = Value::new_list(Some(MaxType::EnumType(enum_def.identifier.clone())), items);
                // Easy peezy!
                new_list
            }

            "contains" => {
                let [Value::EnumDefinition(enum_def), Value::String(name)] = arguments.as_slice() else {
                    panic!("Enum definition task 'contains' expects a string name argument");
                };

                let members = &enum_def.enum_members;
                let found = members.iter().any(|mem| &mem.name == name);
                Value::Boolean(found)
            }

            "count" => {
                let [Value::EnumDefinition(enum_def)] = arguments.as_slice() else {
                    panic!("Enum definition property 'count' expects only a 'self' argument");
                };
                let member_count = enum_def.enum_members.len() as i64;
                Value::Integer(member_count)
            }

            "countTotal" => {
                let [Value::EnumDefinition(enum_def)] = arguments.as_slice() else {
                    panic!("Enum definition property 'countTotal' expects only a 'self' argument");
                };

                // For the recursivity
                // Sub members AND Sub enum references are counted!
                fn members_count(vm: &mut VirtualMachine, member: &EnumMember) -> i64 {
                    let mut this_count = member.sub_members.len() as i64;
                    if let Some(reference) = &member.sub_enum_reference {
                        if let Some(found) = Arc::clone(&vm.enums).get(reference) {
                            this_count += found.enum_members.len() as i64;
                            found.enum_members.iter().for_each(
                                |sub| this_count += members_count(vm, sub)
                            );
                        } else {
                            // Should be unreachable, since an invalid sub reference would be caught earlier
                            unreachable!("Unknown sub-enum reference found: '{}'", reference);
                        }
                    }
                    else {
                        member.sub_members.iter().for_each(
                            |sub| this_count += members_count(vm, sub)
                        );
                    }
                    this_count
                }

                let mut member_count = enum_def.enum_members.len() as i64;
                enum_def.enum_members.iter().for_each(
                    |mem| member_count += members_count(self, mem)
                );
                Value::Integer(member_count)
            }

            "subMembersOf" => {
                let [Value::EnumDefinition(enum_def), Value::String(name)] = arguments.as_slice() else {
                    panic!("Enum definition task 'subMembersOf' expects a string name argument");
                };

                let members = &enum_def.enum_members;
                let found_member = members.iter().find(|mem| &mem.name == name);
                
                if let Some(member) = found_member {
                    let sub_members = &member.sub_members;
                    let items: Vec<Value> = sub_members.iter().map(|sub| Value::EnumMember(sub.clone())).collect();
                    if items.is_empty() {
                        // Instead search for the reference
                        if let Some(reference) = &member.sub_enum_reference {
                            let found = self.enums.get(reference);
                            if let Some(sub_ref) = found {
                                let members = &sub_ref.enum_members;
                                let items: Vec<Value> = members.iter().map(|sub| Value::EnumMember(sub.clone())).collect();
                                if items.is_empty() {
                                    Value::Nil
                                } else {
                                    // STRONG NOTE: The type of the list elements are the SUB-ENUM REFERENCE TYPE, not this current definition's!
                                    let new_list = Value::new_list(Some(MaxType::EnumType(sub_ref.identifier.clone())), items);
                                    new_list
                                }
                            } else {
                                unreachable!("Unknown sub-enum reference given: '{}'", reference);
                            }
                        } else {
                            Value::Nil
                        }
                    } else {
                        let new_list = Value::new_list(Some(MaxType::EnumType(member.enum_name.clone())), items);
                        new_list
                    }
                } else {
                    // This method is safe, it never errors under normal circumstances
                    Value::Nil
                }
            }

            _ => unreachable!("Invalid enum definition method given: '{}'", method)
        }
    }

    pub fn invoke_enum_member_task(&mut self, arguments: Vec<&Value>, method: &str) -> Value {
        match method {
            "enumerable" => {
                let [Value::EnumMember(enum_mem)] = arguments.as_slice() else {
                    panic!("Enum member property 'enumerable' expects only a 'self' argument");
                };
                let enumerable = enum_mem.enumerable;
                Value::Integer(enumerable)
            }

            "parent" => {
                let [Value::EnumMember(enum_mem)] = arguments.as_slice() else {
                    panic!("Enum member property 'parent' expects only a 'self' argument");
                };
                let parent_name = enum_mem.enum_name.clone();
                Value::String(parent_name)
            }

            "toString" => {
                let [Value::EnumMember(enum_mem)] = arguments.as_slice() else {
                    panic!("Enum member task 'toString' expects only a 'self' argument");
                };
                let name = enum_mem.name.clone();
                Value::String(name)
            }

            "subMemberNames" => {
                let [Value::EnumMember(enum_mem)] = arguments.as_slice() else {
                    panic!("Enum member property 'subMemberNames' expects only a 'self' argument");
                };

                if let Some(reference) = &enum_mem.sub_enum_reference {
                    let ref_found = self.enums.get(reference);
                    if let Some(found) = ref_found {
                        let members = &found.enum_members;
                        let items: Vec<Value> = members.iter().map(|mem| Value::String(mem.name.clone())).collect();
                        let new_list = Value::new_list(Some(MaxType::EnumType(found.identifier.clone())), items);
                        new_list
                    } else {
                        unreachable!("Unknown sub-enum reference found: '{}'", reference);
                    }
                }
                else {
                    let members = &enum_mem.sub_members;
                    let items: Vec<Value> = members.iter().map(|mem| Value::String(mem.name.clone())).collect();
                    let new_list = Value::new_list(Some(MaxType::EnumType(enum_mem.enum_name.clone())), items);
                    new_list
                }
            }

            "hasSubMembers" => {
                let [Value::EnumMember(enum_mem)] = arguments.as_slice() else {
                    panic!("Enum member property 'hasSubMembers' expects only a 'self' argument");
                };
                let has_sub_members = !enum_mem.sub_members.is_empty() || enum_mem.sub_enum_reference.is_some();
                Value::Boolean(has_sub_members)
            }

            "contains" => {
                let [Value::EnumMember(enum_mem), Value::String(name)] = arguments.as_slice() else {
                    panic!("Enum member task 'contains' expects a string name argument");
                };

                if let Some(reference) = &enum_mem.sub_enum_reference {
                    let ref_found = self.enums.get(reference);
                    if let Some(found) = ref_found {
                        let members = &found.enum_members;
                        let found = members.iter().any(|mem| &mem.name == name);
                        Value::Boolean(found)
                    } else {
                        unreachable!("Unknown sub-enum reference found: '{}'", reference);
                    }
                }
                else {
                    let members = &enum_mem.sub_members;
                    let found = members.iter().any(|mem| &mem.name == name);
                    Value::Boolean(found)
                }
            }

            "countSubs" => {
                let [Value::EnumMember(enum_mem)] = arguments.as_slice() else {
                    panic!("Enum member property 'count' expects only a 'self' argument");
                };

                // Turns that previous fn from the enum defs methods is pretty useful here too!
                fn members_count(vm: &mut VirtualMachine, member: &EnumMember) -> i64 {
                    let mut this_count = member.sub_members.len() as i64;
                    if let Some(reference) = &member.sub_enum_reference {
                        if let Some(found) = Arc::clone(&vm.enums).get(reference) {
                            this_count += found.enum_members.len() as i64;
                            found.enum_members.iter().for_each(
                                |sub| this_count += members_count(vm, sub)
                            );
                        } else {
                            unreachable!("Unknown sub-enum reference found: '{}'", reference);
                        }
                    }
                    else {
                        member.sub_members.iter().for_each(
                            |sub| this_count += members_count(vm, sub)
                        );
                    }
                    this_count
                }

                let members_count = members_count(self, enum_mem);

                Value::Integer(members_count)
            }

            "subMembersOf" => {
                let [Value::EnumMember(enum_mem), Value::String(name)] = arguments.as_slice() else {
                    panic!("Enum member task 'subMembersOf' expects a string name argument");
                };

                let members = &enum_mem.sub_members;
                let found_member = members.iter().find(|mem| &mem.name == name);
                
                if let Some(member) = found_member {
                    let sub_members = &member.sub_members;
                    let items: Vec<Value> = sub_members.iter().map(|sub| Value::EnumMember(sub.clone())).collect();
                    if items.is_empty() {
                        // Same operations as the enum definition side: Search through the sub-enum reference if found
                        // when no sub members are found
                        if let Some(reference) = &enum_mem.sub_enum_reference {
                            let found = self.enums.get(reference);
                            if let Some(sub_ref) = found {
                                let members = &sub_ref.enum_members;
                                let items: Vec<Value> = members.iter().map(|sub| Value::EnumMember(sub.clone())).collect();
                                if items.is_empty() {
                                    Value::Nil
                                } else {
                                    let new_list = Value::new_list(Some(MaxType::EnumType(sub_ref.identifier.clone())), items);
                                    new_list
                                }
                            } else {
                                unreachable!("Unknown sub-enum reference given: '{}'", reference);
                            }
                        } else {
                            Value::Nil
                        }
                    } else {
                        let new_list = Value::new_list(Some(MaxType::EnumType(member.enum_name.clone())), items);
                        new_list
                    }
                } else {
                    Value::Nil
                }
            }

            _ => unreachable!("Invalid enum member method given: '{}'", method)
        }
    }

    /// Given the enum definition method name, returns the required parameters
    /// for the task and their types, and whether it's a property or not. The
    /// Enum definition is always involved, so a 'self' method has no extra arguments.
    pub fn get_enum_def_method_info(&mut self, method: &str) -> (Vec<MaxType>, bool) {
        match method {
            "memberNames" => (Vec::new(), true),
            "contains" => (vec![MaxType::StringType], false),
            "count" => (Vec::new(), true),
            "countTotal" => (Vec::new(), true),
            "subMembersOf" => (vec![MaxType::StringType], false),

            _ => panic!("Unknown enum definition method name given: '{}'", method)
        }
    }

    /// Directly identical to `get_enum_def_method_arity`, but for enum members instead.
    pub fn get_enum_member_method_info(&mut self, method: &str) -> (Vec<MaxType>, bool) {
        match method {
            "enumerable" => (Vec::new(), true),
            "parent" => (Vec::new(), true),
            "countSubs" => (Vec::new(), true),
            "toString" => (Vec::new(), false),
            "contains" => (vec![MaxType::StringType], false),
            "subMemberNames" => (Vec::new(), true),
            "subMembersOf" => (vec![MaxType::StringType], false),
            "hasSubMembers" => (Vec::new(), true),

            _ => panic!("Unknown enum member method name given: '{}'", method)
        }
    }

    /// Invokes a user-defined task by pushing it onto the CallStack
    pub fn invoke_task(
        &mut self,
        task: TaskInfo,
        module_name: &str,
        argument_count: u64,
        ip: &mut usize,
        active_instructions: &mut Arc<Vec<Op>>,
        extra_scopes: Vec<Arc<HashMap<String, VariableEntry>>>
    ) {
        // Pop arguments from stack
        let mut arguments: Vec<Value> = Vec::with_capacity(argument_count as usize);
        for _ in 0..argument_count {
            if let Some(val) = self.stack.pop() {
                arguments.push(val);
            }
        }

        arguments.reverse();

        let mut kinds: Vec<CodeParamKind> = Vec::new();
        for param in task.parameters.iter() {
            kinds.push(param.parameter_kind.clone());
        }

        // Validates arity
        match CodeParamKind::validate_arity(&kinds, arguments.len()) {
            Ok(()) => {},
            Err(s) => panic!("{}", s)
        };

        // Build parameters scope
        let mut call_scope: HashMap<String, VariableEntry> = HashMap::new();
        // into_iter() -> .next() -> Optionals allowed!
        let mut supplied = arguments.into_iter();

        for parameter in &task.parameters {
            let value = match &parameter.parameter_kind {
                CodeParamKind::Required(typing) => {
                    let argument = supplied.next().expect("arity was validated");
                    if let Some(ensurable) = typing {
                        Self::ensure_compatibility(ensurable, &argument);
                    }
                    argument
                }

                CodeParamKind::Optional(typing) => match supplied.next() {
                    Some(argument) => {
                        if let Some(ensurable) = typing {
                            Self::ensure_compatibility(ensurable, &argument);
                        }
                        argument
                    }
                    // Not supplied: the parameter still exists, it's just nil
                    None => Value::Nil,
                },

                CodeParamKind::Variadic(typing) => {
                    // Everything left over belongs to the variadic
                    let rest: Vec<Value> = supplied.by_ref().collect();

                    if let Some(ensurable) = typing {
                        for item in &rest {
                            Self::ensure_compatibility(ensurable, item);
                        }
                    }

                    // Zero extra arguments gives an empty list
                    Value::new_list(typing.clone(), rest)
                }
            };

            call_scope.insert(
                parameter.name.clone(),
                VariableEntry::new(value.copy_on_store(), Modifiers::e_new(), None, None),
            );
        }

        // Get the bytecode of the modules to look for.
        // This is cleaner than having to pass in the bytecode as a param
        let target = self.modules.get(module_name).cloned()
            .unwrap_or_else(|| panic!("Module '{}' not found", module_name));

        // Record callframe pointing to caller's module/instructions
        self.call_stack.push(CallFrame {
            task_info: Some(task.clone()),
            coroutine_instance: None,
            return_ip: *ip + 1,
            return_instructions: Arc::clone(active_instructions),
            is_lambda: false,
            scope_depth: self.scopes.len(),
            module_name: self.module_name.clone(),
        });
        // Extend any extra scopes now for during the call frame
        self.scopes.extend(extra_scopes);

        self.scopes.push(Arc::new(call_scope));

        // Update VM task definitions to match target module
        self.module_name = module_name.to_string();
        self.task_definitions = Arc::clone(&target.tasks);

        // Switch instruction stream to the target module's instructions
        *active_instructions = Arc::clone(&target.instructions);
        self.active_instructions = Arc::clone(active_instructions);

        // Jump instruction pointer to task entry point
        *ip = task.entry_point as usize;
    }

    /// Invokes a coroutine depending on the type of method given.
    /// Can be run, pause, cancel, or terminate
    pub fn invoke_coroutine(
        &mut self,
        coroutine: &CoroutineHandle,
        method: &str,
        ip: &mut usize,
        active_instr: &mut Arc<Vec<Op>>,
        control_transferred: &mut bool,
    ) {
        let state = coroutine.borrow().execution_state.clone();
        if state == ExecutionState::Dead {
            panic!("Cannot invoke a dead coroutine. Instead, try overriding the dead instance");
        }

        match method {
            "run" => {
                if state == ExecutionState::Running {
                    panic!("Cannot call run() on an already running coroutine");
                }

                // Push a new call telling us what the coroutine is and it's return ip/instructions
                self.call_stack.push(CallFrame {
                    task_info: None,
                    coroutine_instance: Some(Rc::clone(coroutine)),
                    return_ip: *ip + 1,
                    return_instructions: Arc::clone(active_instr),
                    is_lambda: false,
                    scope_depth: self.scopes.len(),
                    module_name: self.module_name.clone()
                });

                // Get the saved scopes if existing
                let saved_scopes = coroutine.borrow_mut().saved_scopes.take();

                if let Some(saved_scopes) = saved_scopes {
                    // Automatically go into the saved scopes that were already existing if needed!
                    self.scopes.extend(saved_scopes);
                } else {
                    self.scopes.push(Arc::new(HashMap::new()));
                }

                // And now we just restore to original place!
                let mut coroutine = coroutine.borrow_mut();
                coroutine.run();

                // Fetch the target module's instructions using coroutine_ref.module_name!
                let target_module_name = coroutine.module_name.clone();
                let target_bytecode = self.modules.get(&target_module_name)
                    .cloned()
                    .unwrap_or_else(|| panic!("Module '{}' not found for coroutine execution", target_module_name));

                // Reset back to norms!
                self.module_name = target_module_name;
                self.task_definitions = Arc::clone(&target_bytecode.tasks);

                *ip = coroutine.instruction_point as usize;
                *active_instr = Arc::clone(&target_bytecode.instructions);

                self.active_instructions = Arc::clone(active_instr);

                // Set to true, as it tells the call to not push anything further into the stack!
                *control_transferred = true;
            }

            "pause" => {
                if state == ExecutionState::Idle {
                    panic!("Cannot call pause() on an idle coroutine");
                }
                if state == ExecutionState::Paused {
                    panic!("Cannot call pause() on an already paused coroutine");
                }

                // If we are outside the coroutine, no need to exit it!
                if !self.is_current_coroutine(coroutine) {
                    coroutine.borrow_mut().pause();
                    return;
                }

                let frame = self.call_stack.pop().expect("active coroutine frame");
                let coroutine_reenterable = self.scopes.len().saturating_sub(frame.scope_depth);
                let saved_scopes = self.scopes[frame.scope_depth..frame.scope_depth + coroutine_reenterable].to_vec();
                
                {
                    // Get the coroutine. This is placed within a block as we are SHADOWING the coroutine (borrowing it here)
                    let mut coroutine = coroutine.borrow_mut();

                    // And pause it all! The instruction also will be put in the position right after the pausing!
                    coroutine.instruction_point = (*ip + 1) as u64;
                    coroutine.pause();
                    coroutine.saved_scopes = Some(saved_scopes);
                }

                // Restore to original position and push nil into the stack. Cause why not!
                self.restore_caller(frame, ip, active_instr);
                self.stack.push(Value::Nil);

                *control_transferred = true;
            }

            "cancel" => {
                if state == ExecutionState::Idle {
                    panic!("Cannot cancel an idle coroutine");
                }

                // Get the active index within the stack of where this frame is
                // NOTE: It's indexed via rposition (from the end), and searches for the coroutine to cancel
                let active_frame_index = self.call_stack.iter().rposition(|frame| {
                    frame.coroutine_instance.as_ref()
                        .is_some_and(|active| Rc::ptr_eq(active, coroutine))
                });

                // As usual. cancel the coroutine and reset it's ip and saved scopes
                {
                    let mut coroutine = coroutine.borrow_mut();

                    coroutine.cancel();
                    coroutine.instruction_point = coroutine.entry_point;
                    coroutine.saved_scopes = None;
                }

                // Now we get how far in we indexed if possible
                let Some(frame_index) = active_frame_index else {
                    return;
                };

                // Now we split the callstack off at where we found the cancellable coroutine
                let mut cancelled_frames = self.call_stack.split_off(frame_index);
                // And remove them!
                let frame = cancelled_frames.remove(0);

                // In each coroutine we cancel, also reset their properties
                for nested_frame in cancelled_frames {
                    if let Some(nested_coroutine) = nested_frame.coroutine_instance {
                        let mut nested_coroutine = nested_coroutine.borrow_mut();

                        nested_coroutine.cancel();
                        nested_coroutine.instruction_point = nested_coroutine.entry_point;
                        nested_coroutine.saved_scopes = None;
                    }
                }

                self.restore_caller(frame, ip, active_instr);

                // The cancelled coroutine's run call completes with nil.
                self.stack.push(Value::Nil);

                *control_transferred = true;
            }

            "terminate" => {
                // Given logic from cancel()
                let active_frame_index = self.call_stack.iter().rposition(|frame| {
                    frame.coroutine_instance.as_ref()
                        .is_some_and(|active| Rc::ptr_eq(active, coroutine))
                });

                // We KILL the coroutine
                {
                    let mut coroutine = coroutine.borrow_mut();

                    coroutine.terminate();
                    coroutine.saved_scopes = None;
                }

                let Some(frame_index) = active_frame_index else {
                    return;
                };

                let mut cancelled_frames = self.call_stack.split_off(frame_index);
                let frame = cancelled_frames.remove(0);

                // Kill all coroutines within the coroutine! A bit of a coroutine-cide, but...
                for nested_frame in cancelled_frames {
                    if let Some(nested_coroutine) = nested_frame.coroutine_instance {
                        let mut nested_coroutine = nested_coroutine.borrow_mut();

                        nested_coroutine.terminate();
                        nested_coroutine.instruction_point = nested_coroutine.entry_point;
                        nested_coroutine.saved_scopes = None;
                    }
                }
                
                self.restore_caller(frame, ip, active_instr);
                self.stack.push(Value::Nil); // Push nil through

                *control_transferred = true;
            }
            _ => panic!("Unknown method for invoking a coroutine found: {}", method),
        }
    }

    /// Helper function to check if the current call in the callstack is the coroutine given
    fn is_current_coroutine(&self, coroutine: &CoroutineHandle) -> bool {
        self.call_stack
            .last()
            .and_then(|frame| frame.coroutine_instance.as_ref())
            .is_some_and(|active| Rc::ptr_eq(active, coroutine))
    }

    /// Returns a callframe back to it's original call place, utilising it's return ip, and also resetting the active instructions to what is given.
    fn restore_caller(&mut self, frame: CallFrame, ip: &mut usize, instructions: &mut Arc<Vec<Op>>) {
        // Truncate very neatly just drops all the scopes the frame call went through, returning to the original scope
        self.scopes.truncate(frame.scope_depth);

        // Yada yada
        *ip = frame.return_ip;
        *instructions = frame.return_instructions;

        self.active_instructions = Arc::clone(instructions);
    }

    /**
        Checks if a value and the expected type are compatible. Returns a Boolean of the result in the end.
        This function is used for runtime during Virtual Machine execution.

        ### Example
        A String Value and String Type are compatible, but not a Boolean Value and StringType.
        An Integer Value and a Number Type also works.

        ```
        let int = Value::Integer(5);

        let boolean = Value::Boolean(true);

        println!("{}", MaxType::check_value_compatibility(MaxType::IntegerType, int)); // True
        println!("{}", MaxType::check_value_compatibility(MaxType::StringType, boolean)); // False
        println!("{}", MaxType::check_value_compatibility(MaxType::NumberType, int)); // True
        ```
    */
    pub fn check_value_compatibility(expected_type: &MaxType, value: &Value) -> bool {
        match (expected_type, value) {
            (MaxType::IntegerType, Value::Integer(_)) => true,
            (MaxType::FloatType, Value::Float(_)) => true,
            (MaxType::FloatType, Value::Integer(_)) => true,
            
            // NumberType allows both Integer and Float runtime values
            (MaxType::NumberType, Value::Integer(_)) => true,
            (MaxType::NumberType, Value::Float(_)) => true,

            (MaxType::StringType, Value::String(_)) => true,

            // Possible or Boolean, it works!
            (MaxType::BooleanType, Value::Boolean(_)) => true,
            (MaxType::BooleanType, Value::Possible(_)) => true,
            (MaxType::PossibleType, Value::Possible(possible)) => possible.borrow().current.is_none(),

            (MaxType::ListType(expected_elements), Value::List(list_vals)) => {
                // This gets the elements, iterates and puts a closure upon all of them, checking if they are compatible with the element type!
                let elements_ok = match expected_elements {
                    Some(e_type) => list_vals.borrow().items.iter().all(|e| Self::check_value_compatibility(e_type, e)),
                    None => true,
                };
                elements_ok
            },
            
            (MaxType::DictionaryType(expected_key, expected_val), Value::Dictionary(dictionary)) => {
                let dictionary = dictionary.borrow();
                // If dictionary types are specified, check elements; if no specifications, allow any
                let key_ok = match expected_key {
                    Some(k_type) => dictionary.keys.iter().all(|k| Self::check_value_compatibility(k_type, k)),
                    None => true,
                };
                let val_ok = match expected_val {
                    Some(v_type) => dictionary.values.iter().all(|v| Self::check_value_compatibility(v_type, v)),
                    None => true,
                };
                key_ok && val_ok
            },

            (MaxType::TupleType(principal_type), Value::Tuple(tup_val)) => {
                let tup_val = tup_val.borrow();
                let principal_len = principal_type.len();
                // Specified type length must match
                if principal_len != tup_val.items.len() {
                    return false;
                }
                if let Some(tup_types) = &tup_val.principal_type {
                    if tup_types != principal_type {
                        return false;
                    }
                }
                // No typing means requiring an implicit check
                else {
                    let implied: &Vec<MaxType> = &tup_val.items.iter().map(|val| val.get_type()).collect();
                    if implied != principal_type {
                        return false;
                    }
                }
                true
            }

            (MaxType::CoroutineType, Value::Coroutine(_)) => true,
            (MaxType::TaskType(t), Value::Lambda(l)) => {
                // Check if argument count also works!
                if *t as u64 == l.definition.arity {
                    return true
                }
                false
            },

            (MaxType::EnumType(t), Value::EnumDefinition(e)) => t == &e.identifier,
            (MaxType::EnumType(t), Value::EnumMember(mem)) => if let Some(sub) = mem.sub_pathing.first() {
                t == &mem.enum_name || t == &sub.0
            } else { t == &mem.enum_name }

            (MaxType::ObjectType(o), Value::ObjectDefinition(def)) => o == &def.identifier,
            (MaxType::ObjectType(o), Value::ObjectLike(o_like)) => o == &o_like.borrow().definition.structure.identifier,

            // These two are special!
            (MaxType::NoType, _) => true,
            (_, Value::Nil) => true,
            
            _ => false,
        }
    }

    /// A function that errs when the value is not compatible with the given type.
    /// Calls `MaxType::check_value_compatibility()` to do so.
    pub fn ensure_compatibility(expected_type: &MaxType, value: &Value) {
        if !Self::check_value_compatibility(expected_type, value) {
            panic!("Invalid Type Compatibility! Expected type '{}', got Value '{}'", expected_type, value.get_type());
        }
    }

    /// Stamps a type unto a value, depending on what kind of iterable type is given.
    /// This only works on values that don't already have element types
    fn tag_collection_type(expected: &MaxType, val: &Value) {
        match (expected, val) {
            (MaxType::ListType(Some(inner)), Value::List(list)) => {
                let mut list = list.borrow_mut();
                if list.element_type.is_none() {
                    list.element_type = Some((**inner).clone());
                }
            }

            (MaxType::DictionaryType(key, value), Value::Dictionary(dict)) => {
                let mut dict = dict.borrow_mut();
                if dict.key_type.is_none() {
                    dict.key_type = key.as_ref().map(|k| (**k).clone());
                }
                if dict.value_type.is_none() {
                    dict.value_type = value.as_ref().map(|v| (**v).clone());
                }
            }

            _ => {}
        }
    }
}