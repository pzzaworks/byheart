//! What the types bring that are a part of Python itself and have no source.

const ERROR: &[&str] = &["args", "with_traceback", "add_note"];
const NUMBER: &[&str] = &["real", "imag", "conjugate", "as_integer_ratio", "from_bytes", "to_bytes", "bit_length", "bit_count", "numerator", "denominator", "is_integer", "fromhex", "hex", "from_number"];
const TEXT: &[&str] = &[
    "capitalize", "casefold", "center", "count", "decode", "encode", "endswith", "expandtabs", "find", "format", "format_map", "fromhex", "hex", "index", "isalnum", "isalpha", "isascii", "isdecimal", "isdigit", "isidentifier", "islower", "isnumeric", "isprintable", "isspace", "istitle", "isupper", "join", "ljust", "lower", "lstrip", "maketrans", "partition",
    "removeprefix", "removesuffix", "replace", "rfind", "rindex", "rjust", "rpartition", "rsplit", "rstrip", "split", "splitlines", "startswith", "strip", "swapcase", "title", "translate", "upper", "zfill",
];
const LIST: &[&str] = &["append", "clear", "copy", "count", "extend", "index", "insert", "pop", "remove", "reverse", "sort"];
const SET: &[&str] = &["add", "clear", "copy", "difference", "difference_update", "discard", "intersection", "intersection_update", "isdisjoint", "issubset", "issuperset", "pop", "remove", "symmetric_difference", "symmetric_difference_update", "union", "update"];
const DICT: &[&str] = &["clear", "copy", "fromkeys", "get", "items", "keys", "pop", "popitem", "setdefault", "update", "values"];

/// The newest Python whose types are known here.
const KNOWN: (u32, u32) = (3, 15);

/// The public members of a type, without those that every object has.
pub fn members(name: &str) -> Option<Vec<&'static str>> {
    let own: &[&str] = match name {
        "str" => TEXT,
        "bytes" => TEXT,
        "bytearray" => return Some([TEXT, LIST, &["resize", "take_bytes"]].concat()),
        "int" | "float" | "complex" | "bool" => NUMBER,
        "list" => LIST,
        "tuple" => &["count", "index"],
        "range" => &["count", "index", "start", "step", "stop"],
        "slice" => &["indices", "start", "step", "stop"],
        "dict" => DICT,
        "set" | "frozenset" => SET,
        "property" => &["deleter", "fget", "fset", "fdel", "getter", "setter"],
        "type" => &["mro"],
        "staticmethod" | "classmethod" | "super" | "object" => &[],
        "OSError" | "IOError" | "EnvironmentError" | "BlockingIOError" | "ChildProcessError" | "ConnectionError" | "BrokenPipeError" | "ConnectionAbortedError" | "ConnectionRefusedError" | "ConnectionResetError" | "FileExistsError" | "FileNotFoundError" | "InterruptedError" | "IsADirectoryError" | "NotADirectoryError" | "PermissionError" | "ProcessLookupError" | "TimeoutError" => return Some([ERROR, &["errno", "strerror", "filename", "filename2", "winerror", "characters_written"]].concat()),
        "ImportError" | "ModuleNotFoundError" => return Some([ERROR, &["msg", "name", "path", "name_from"]].concat()),
        "AttributeError" | "NameError" | "UnboundLocalError" => return Some([ERROR, &["name", "obj"]].concat()),
        "StopIteration" => return Some([ERROR, &["value"]].concat()),
        "SystemExit" => return Some([ERROR, &["code"]].concat()),
        "SyntaxError" | "IndentationError" | "TabError" => return Some([ERROR, &["msg", "filename", "lineno", "offset", "text", "end_lineno", "end_offset", "print_file_and_line"]].concat()),
        "UnicodeDecodeError" | "UnicodeEncodeError" | "UnicodeTranslateError" => return Some([ERROR, &["encoding", "object", "start", "end", "reason"]].concat()),
        "BaseExceptionGroup" | "ExceptionGroup" => return Some([ERROR, &["message", "exceptions", "subgroup", "split", "derive"]].concat()),
        "_IOBase" => STREAM,
        "_RawIOBase" => return Some([STREAM, &["read", "readall", "readinto", "write"]].concat()),
        "_BufferedIOBase" => return Some([STREAM, &["detach", "raw", "read", "read1", "readinto", "readinto1", "write"]].concat()),
        "_TextIOBase" => return Some([STREAM, &["detach", "encoding", "errors", "newlines", "read", "write"]].concat()),
        "BaseException" | "Exception" | "GeneratorExit" | "KeyboardInterrupt" | "StopAsyncIteration" => ERROR,
        name if (name.ends_with("Error") || name.ends_with("Warning")) && ERRORS.contains(&name) => ERROR,
        _ => return None,
    };
    Some(own.to_vec())
}

const STREAM: &[&str] = &["close", "closed", "fileno", "flush", "isatty", "readable", "readline", "readlines", "seek", "seekable", "tell", "truncate", "writable", "writelines"];
const ERRORS: &[&str] = &[
    "ArithmeticError", "AssertionError", "BufferError", "BytesWarning", "DeprecationWarning", "EOFError", "EncodingWarning", "FloatingPointError", "FutureWarning", "ImportWarning", "IndexError", "KeyError", "LookupError", "MemoryError", "NotImplementedError", "OverflowError", "PendingDeprecationWarning", "PythonFinalizationError", "RecursionError",
    "ReferenceError", "ResourceWarning", "RuntimeError", "RuntimeWarning", "SyntaxWarning", "SystemError", "TypeError", "UnicodeError", "UnicodeWarning", "UserWarning", "ValueError", "Warning", "ZeroDivisionError",
];

pub fn has(name: &str) -> bool {
    members(name).is_some()
}

/// Whether the types of a Python may have more than is known here.
pub fn newer(python: (u32, u32)) -> bool {
    python > KNOWN
}

/// What every object has: `__init__`, `__class__`.
pub fn object(name: &str) -> bool {
    name.starts_with("__") && name.ends_with("__")
}
