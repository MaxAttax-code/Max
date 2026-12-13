use crate::{natives::{NativeRegistry, NativeProperty, ParamSpec}, vm::{VirtualMachine, Value}};
use max_bytecode::MaxType::{self, *};
use super::{NativeTask, NativeTarget};


// |||||||||||||||||||||||||||||||||||||||| \\


pub fn register_module(registry: &mut NativeRegistry) {

    // ----- REGISTERING TASKS ----- \\

    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "add",
            None,
            vec![ParamSpec::required(ListType(None)), ParamSpec::required_none()],
            self::list_add,
            true
        ).doc("Pushes an item into the back of the list. List element types come into play here")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "addRange",
            None,
            vec![ParamSpec::required(ListType(None)), ParamSpec::variadic_none()],
            self::list_add_range,
            true
        ).doc("Pass as many arguments as needed to add all into the back of the list, in order of the arguments")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "concatenate",
            None,
            vec![ParamSpec::required(ListType(None)), ParamSpec::required(ListType(None))],
            self::list_concatenate,
            true
        ).doc("Merges this list with another, where the other lists items are appended to the back of this one")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "combine",
            None,
            vec![ParamSpec::required(ListType(None)), ParamSpec::required(ListType(None))],
            self::list_combine,
            true
        ).doc("Merges this list and another, preventing any overlaying items from being added")
    );

    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "insert",
            None,
            vec![ParamSpec::required(ListType(None)), ParamSpec::required(IntegerType), ParamSpec::required_none()],
            self::list_insert,
            true
        ).doc("Insert an item at the given index of the list. This errs if the index is out of bounds")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "removeAt",
            None,
            vec![ParamSpec::required(ListType(None)), ParamSpec::required(IntegerType)],
            self::list_remove_at,
            true
        ).doc("Removes the item at the given index of this list. If the index points to nothing, then nothing is done")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "trimExcess",
            None,
            vec![ParamSpec::required(ListType(None)), ParamSpec::required(IntegerType)],
            self::list_trim_excess,
            true
        ).doc("Removes all elements from the list that are after the given index")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "contains",
            Some(BooleanType),
            vec![ParamSpec::required(ListType(None)), ParamSpec::required_none()],
            self::list_contains,
            false
        ).doc("Checks if the list contains the given element. The list element type does not hinder this process at all")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "clear",
            None,
            vec![ParamSpec::required(ListType(None))],
            self::list_clear,
            true
        ).doc("Clears the entire list, removing all elements. This does so in-place")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "reverse",
            Some(ListType(None)),
            vec![ParamSpec::required(ListType(None))],
            self::list_reverse,
            false
        ).doc("Returns the list with it's order flipped, where items at the back and front switch places. An item in the middle of an odd-amount list stays the same")
    );
    
    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "join",
            Some(StringType),
            vec![ParamSpec::required(ListType(None)), ParamSpec::optional(StringType)],
            self::list_join,
            false
        ).doc("Joins all items within the list into a string. An optional delimiter can be given to seperate each item")
    );

    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "map",
            Some(ListType(None)),
            vec![ParamSpec::required(ListType(None)), ParamSpec::required(TaskType(1))],
            self::list_map,
            false
        ).doc("Maps each item in the list with the given lambda. This does not mutate it in-place")
    );

    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "filter",
            Some(ListType(None)),
            vec![ParamSpec::required(ListType(None)), ParamSpec::required(TaskType(1))],
            self::list_filter,
            false
        ).doc("Returns the list with all elements filtered by a given lambda. The lambda must return a boolean, where true means the item is preserved, and false means the item is thrown away")
    );

    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "getEnumerator",
            Some(DictionaryType(Some(Box::new(IntegerType)), None)), // We do guarantee than the enumerator keys are integers!
            vec![ParamSpec::required(ListType(None))],
            self::list_get_enumerator,
            false
        ).doc("Returns a dictionary of this list, where the keys are the enumerated counters, and the values the items of the list")
    );

    registry.register_task(
        NativeTarget::Type("ListType"),
        NativeTask::new(
            "findIndex",
            Some(IntegerType), // We do guarantee than the enumerator keys are integers!
            vec![ParamSpec::required(ListType(None)), ParamSpec::required_none()],
            self::list_find_index,
            false
        ).doc("Finds the integer index of the first occurrence of the given item within this list")
    );


    // ----- REGISTERING TASKS ----- \\

    
    registry.register_property(
        NativeTarget::Type("ListType"),
        NativeProperty::new(
            "length",
            Some(IntegerType),
            ListType(None),
            self::list_length
        ).doc("Returns the list length. This is not 0-based, so the first count is always 1")
    );
    
    registry.register_property(
        NativeTarget::Type("ListType"),
        NativeProperty::new(
            "isEmpty",
            Some(BooleanType),
            ListType(None),
            self::list_is_empty
        ).doc("If the list is empty or not")
    );
    
    registry.register_property(
        NativeTarget::Type("ListType"),
        NativeProperty::new(
            "first",
            None,
            ListType(None),
            self::list_first
        ).doc("Gets the first element of the list. An empty list returns nil for this")
    );
    
    registry.register_property(
        NativeTarget::Type("ListType"),
        NativeProperty::new(
            "last",
            None,
            ListType(None),
            self::list_last
        ).doc("Gets the last element of the list. An empty list returns nil for this")
    );
}


/*
    --------------------------
    ----- TASK FUNCTIONS -----
    --------------------------
*/


pub fn list_add(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), item] = args.as_slice() else {
        panic!("List task add expects a list receiver and one item");
    };

    let mut list = list.borrow_mut();

    if let Some(element_type) = &list.element_type {
        VirtualMachine::ensure_compatibility(element_type, item);
    }

    // Simply push to the list, as it is a Mutable reference, so it automatically changes for us without having to reassign anything!
    list.items.push(item.copy_on_store());
    drop(list);
    // We notify the VM that the collection has changed (for possible values to react to)
    vm.notify_collection_changed(&args[0]);

    Value::Nil
}

pub fn list_add_range(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let mut args_iter = args.into_iter();

    let list_handle = match args_iter.next() {
        Some(Value::List(l)) => l,

        _ => panic!("List task addRange requires a list reciever")
    };

    let mut list = list_handle.borrow_mut();

    // Just push in the remaining elements!
    for element in args_iter {
        // Yo ho ho! It's a repeating flow!
        if let Some(element_type) = &list.element_type {
            VirtualMachine::ensure_compatibility(element_type, &element);
        }

        list.items.push(element.copy_on_store());
    }

    drop(list);
    vm.notify_collection_changed(&Value::List(list_handle));
    Value::Nil
}

pub fn list_concatenate(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), Value::List(appendable)] = args.as_slice() else {
        panic!("List task add (multiple variant) expects a list receiver and items of any amount");
    };

    let mut list = list.borrow_mut();
    let appendable = appendable.borrow();
    // We need this to use `copy_on_store` properly
    let mut items: Vec<Value> = Vec::new();

    if let Some(element_type) = &list.element_type {
        for item in &appendable.items {
            VirtualMachine::ensure_compatibility(element_type, item);
            items.push(item.copy_on_store());
        }
    }


    list.items.extend(items);
    drop(appendable);
    drop(list);

    vm.notify_collection_changed(&args[0]);
    Value::Nil
}

pub fn list_combine(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), Value::List(appendable)] = args.as_slice() else {
        panic!("List task combine expects a list receiver and items of any amount");
    };

    let mut list = list.borrow_mut();
    let appendable = appendable.borrow();
    let mut items: Vec<Value> = Vec::new();

    if let Some(element_type) = &list.element_type {
        for item in &appendable.items {
            VirtualMachine::ensure_compatibility(element_type, item);
            items.push(item.copy_on_store());
        }
    }

    // Difference from concatenate is that it does not allow duplicates!
    for item in items {
        if list.items.contains(&item) {
            continue;
        }
        else {
            list.items.push(item);
        }
    }

    drop(appendable);
    drop(list);

    vm.notify_collection_changed(&args[0]);
    Value::Nil
}

pub fn list_insert(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), Value::Integer(index), item] = args.as_slice() else {
        panic!("List task insert expects a list reciever, index and one item")
    };

    let mut list = list.borrow_mut();

    if let Some(element_type) = &list.element_type {
        VirtualMachine::ensure_compatibility(element_type, item);
    }

    if *index as usize > list.items.len() {
        panic!("List task insert errored: Index given was larger than the lists length")
    }

    list.items.insert(*index as usize, item.copy_on_store());
    drop(list);

    vm.notify_collection_changed(&args[0]);
    Value::Nil
}

pub fn list_remove_at(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), Value::Integer(index)] = args.as_slice() else {
        panic!("List task removeAt expects a list reciever and an index")
    };

    let mut list = list.borrow_mut();

    if *index as usize > list.items.len() {
        return Value::Nil
    }

    list.items.remove(*index as usize);
    drop(list);

    vm.notify_collection_changed(&args[0]);
    Value::Nil
}

pub fn list_trim_excess(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), Value::Integer(count)] = args.as_slice() else {
        panic!("List task trimExcess expects a list reciever and a count")
    };

    let mut list = list.borrow_mut();

    list.items.truncate(*count as usize);
    drop(list);

    vm.notify_collection_changed(&args[0]);
    Value::Nil
}

pub fn list_copy(_vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list)] = args.as_slice() else {
        panic!("List task copy expects a list reciever only")
    };

    let list = list.borrow();
    // Here we DO want to clone the items raw!
    let copied_items = list.items.clone();

    // No element type is given, that's for the user to decide!
    Value::new_list(None, copied_items)
}

pub fn list_contains(_vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), item] = args.as_slice() else {
        panic!("List task contains expects a list reciever and one item")
    };

    let list = list.borrow();
    let contains_answer: bool = list.items.contains(item);

    Value::Boolean(contains_answer)
}

pub fn list_clear(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list)] = args.as_slice() else {
        panic!("List task clear expects a list reciever only")
    };

    let mut list = list.borrow_mut();

    list.items.clear();
    drop(list);

    vm.notify_collection_changed(&args[0]);

    Value::Nil
}

pub fn list_reverse(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list)] = args.as_slice() else {
        panic!("List task reverse expects a list reciever only")
    };

    let mut list = list.borrow_mut();

    list.items.reverse();
    drop(list);

    vm.notify_collection_changed(&args[0]);

    Value::Nil
}

pub fn list_join(_vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let mut args_iter = args.into_iter();

    let list = match args_iter.next() {
        Some(Value::List(l)) => l,

        _ => panic!("List task join expected a list reciever"),
    };

    // We can handle if the seperator is not supplied!
    let separator = match args_iter.next() {
        Some(Value::String(s)) => s,

        Some(_) => panic!("Global task input expected string prompt"),

        None => String::new(), // Just ""
    };

    let list = list.borrow();

    // We perform on each item in the list our helper function
    let joined_str = list
        .items
        .iter()
        .map(|item| value_to_string_via_seperator(item, &separator))
        .collect::<Vec<String>>()
        .join(&separator);

    Value::String(joined_str)
}

pub fn list_map(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), Value::Lambda(lambda)] = args.as_slice() else {
        panic!("List task map expects a list reciever and a lambda predicate")
    };

    let (list_items, list_type) = {
        let list = list.borrow();
        (list.items.clone(), list.element_type.clone())
    };

    // Via the VMs built in method, call a lambda for each value in the list!
    let mapped_items = list_items
        .into_iter()
        .map(|item| vm.call_lambda(lambda, vec![item]))
        .collect();

    // Create a new list via the mapped items
    // The element type is resupported if needed
    Value::new_list(list_type, mapped_items)
}

pub fn list_filter(vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), Value::Lambda(lambda)] = args.as_slice() else {
        panic!("List task map expects a list reciever and a lambda predicate")
    };

    let (list_items, list_type) = {
        let list = list.borrow();
        (list.items.clone(), list.element_type.clone())
    };

    // I.e. A Vector of items that PASSED the predicate
    let mut filtered_items: Vec<Value> = Vec::new();

    // Perform the lambda on each item
    for item in list_items {
        // Execute the lambda with the current item as its argument
        let condition = vm.call_lambda(&lambda, vec![item.clone()]);

        // Validate that the predicate returned a Boolean
        match condition {
            // If true, keep it, else filter it out!
            Value::Boolean(keep) => {
                if keep {
                    filtered_items.push(item);
                }
            }
            _ => panic!("Filter predicate must return a Boolean value"),
        }
    }

    // Now return the new filtered list!
    Value::new_list(list_type, filtered_items)
}

pub fn list_get_enumerator(_vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let list = match &args[0] {
        Value::List(list) => list.borrow(),

        _ => panic!("List task getEnumerator expected a list reciever")
    };
    
    // Very nicely just iterate throguh the items, enumerate it, ->
    // map each index and item, giving us their Values (items are unfortunately cloned), ->
    // Then we unzip and are left with the vectors!
    let (indexes, items): (Vec<Value>, Vec<Value>) = list
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| (Value::Integer(index as i64), item.clone()))
        .unzip();

    // Now into one dictionary! With the types very nicely put for us too :)))))
    // We always allow true, because a list can have duplicates whenever it wants
    let new_dict = Value::new_dictionary(Some(MaxType::StringType), list.element_type.clone(), Some(true), indexes, items);
    new_dict
}

pub fn list_find_index(_vm: &mut VirtualMachine, args: Vec<Value>) -> Value {
    let [Value::List(list), value] = args.as_slice() else {
        panic!("List task findIndex expects a list receiver and a valid value");
    };
    
    let list = list.borrow();
    // The found value
    let found = list.items.iter().position(|x| x == value);
    let index = match found {
        // Get as an i64, or -1 if not found
        Some(u) => u as i64,
        None => -1
    };

    Value::Integer(index)
}



/*
    ----------------------------
    ----- PROPERTY GETTERS -----
    ----------------------------
*/


pub fn list_length(_vm: &mut VirtualMachine, s_arg: Value) -> Value {
    let list = match s_arg {
        Value::List(list) => list,

        _ => panic!("List property length was called on {}", s_arg)
    };

    let list = list.borrow();
    let length = list.items.len();

    Value::Integer(length as i64)
}

pub fn list_is_empty(_vm: &mut VirtualMachine, s_arg: Value) -> Value {
    let list = match s_arg {
        Value::List(list) => list,

        _ => panic!("List property isEmpty was called on {}", s_arg)
    };

    let list = list.borrow();
    let length = list.items.len();

    // Just check if the length is 0
    Value::Boolean(length == 0)
}

pub fn list_first(_vm: &mut VirtualMachine, s_arg: Value) -> Value {
    let list = match s_arg {
        Value::List(list) => list,

        _ => panic!("List property length was called on {}", s_arg)
    };

    let list = list.borrow();
    let first = list.items.first().unwrap_or(&Value::Nil);

    // First can be any kind of value, keep in mind
    first.clone()
}

pub fn list_last(_vm: &mut VirtualMachine, s_arg: Value) -> Value {
    let list = match s_arg {
        Value::List(list) => list,

        _ => panic!("List property length was called on {}", s_arg)
    };

    let list = list.borrow();
    let last = list.items.last().unwrap_or(&Value::Nil);

    last.clone()
}


/* ----- HELPER FUNCTIONS ----- */

fn value_to_string_via_seperator(value: &Value, seperator: &str) -> String {
    let string = match value {
        // All of em into a string!
        Value::String(s) => s.clone(),
        Value::Integer(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Boolean(bl) => bl.to_string(),
        Value::Possible(_) => value.to_string(),
        Value::Nil => String::from("nil"),
        Value::List(list) => {
            let items = list.borrow().items.clone();
            let collected: Vec<String> = items.iter().map(|item| value_to_string_via_seperator(item, seperator)).collect();

            // All the items will be joined with the seperator inside as well!
            collected.join(seperator)
        }
        Value::Dictionary(dictionary) => {
            let dict = dictionary.borrow();

            let mapped: Vec<String> = dict.keys.iter()
                            .zip(dict.values.iter())
                            .map(|(k, v)| format!("{}{}{}", value_to_string_via_seperator(k, seperator), seperator, value_to_string_via_seperator(v, seperator)))
                            .collect();

            mapped.join(seperator)
        }
        Value::Tuple(tuple) => {
            let items = tuple.borrow().items.clone();
            let collected: Vec<String> = items.iter().map(|item| value_to_string_via_seperator(item, seperator)).collect();
            collected.join(seperator)
        }
        // Unfortunately, coroutines don't pass in their name. So this is the best we can do
        Value::Coroutine(_) => String::from("CoroutineInstance"),
        Value::Lambda(lam) => {
            let lambda = &lam.definition;

            lambda.id.to_string()
        }
        Value::EnumDefinition(enums) => {
            let enum_members = &enums.enum_members;

            let mapped: Vec<String> = enum_members.iter()
                .map(|member| format!("{}", value_to_string_via_seperator(&Value::String(member.enum_name.clone()), seperator)))
                .collect();

            mapped.join(seperator)
        }
        Value::EnumMember(member) => format!("{}", member.full_name()),

        Value::ObjectDefinition(obj_def) => format!("{}", obj_def.identifier),
        Value::ObjectLike(object) => format!("{}", object.borrow().definition.structure.identifier)
    };

    string
}