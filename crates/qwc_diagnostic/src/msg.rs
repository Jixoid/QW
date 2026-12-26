// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use crate::{CodedMsg, FmtMsg};

// Coded Messages
pub const MUTUALLY_CONTRADICTORY_DEFINITIONS: CodedMsg =
	CodedMsg::new(0x0001, "mutually contradictory definitions");
pub const CANNOT_FIELD_ACCESS_AFTER_MEMBER: CodedMsg = CodedMsg::new(
	0x0002,
	"cannot use `::` on a field access expression, use type name instead",
);
pub const UNKNOWN_ATTRIBUTE: CodedMsg = CodedMsg::new(0x0003, "unknown attribute: `{}`");
pub const CANNOT_CONVERT_TO_INT: CodedMsg = CodedMsg::new(0x0004, "cannot convert to int");
pub const COULD_NOT_FIND_MODULE_FILE: CodedMsg =
	CodedMsg::new(0x0005, "could not find module file");
pub const CANNOT_FIND_X_IN_SCOPE: CodedMsg =
	CodedMsg::new(0x0006, "cannot find `{}` in this scope");
pub const NOT_FOUND_IN_SCOPE: CodedMsg = CodedMsg::new(0x0007, "`{}` not found in `{}` scope");
pub const LOOP_BRANCHES_HAVE_INCOMPATIBLE_TYPE: CodedMsg =
	CodedMsg::new(0x0008, "branches have incompatible types");
pub const CANNOT_ASSIGN_IMMUTABLE: CodedMsg =
	CodedMsg::new(0x0009, "cannot assign to immutable expression");
pub const CANNOT_ASSIGN_RVALUE: CodedMsg = CodedMsg::new(0x000a, "cannot assign to rvalue");
pub const VARIABLE_REQUIRES_INITIALIZER: CodedMsg =
	CodedMsg::new(0x000b, "variable `{}` requires an initializer expression");
pub const MISMATCHED_TYPES: CodedMsg =
	CodedMsg::new(0x000c, "mismatched types: expected `{}`, found `{}`");
pub const DST_TYPES_CANNOT_EXIST_IN_X: CodedMsg =
	CodedMsg::new(0x000d, "DST types cannot exist within a {}");
pub const META_TYPES_CANNOT_EXIST_IN_X: CodedMsg =
	CodedMsg::new(0x000e, "meta types cannot exist within a {}");
pub const FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED: CodedMsg = CodedMsg::new(
	0x000f,
	"function takes {} arguments but {} arguments were supplied",
);
pub const ONLY_TYPES_CAN_BE_INITIALIZED_IN_THIS_WAY: CodedMsg =
	CodedMsg::new(0x0010, "only types can be initialized in this way");
pub const FIELD_X_SPECIFIED_MORE_THAN_ONCE: CodedMsg =
	CodedMsg::new(0x0011, "field `{}` specified more than once");
pub const HAS_NO_FIELD_NAMED_X: CodedMsg = CodedMsg::new(0x0012, "has no field named `{}`");
pub const HAS_NO_MEMBER_NAMED_X: CodedMsg =
	CodedMsg::new(0x0012, "`{}` has no field or method named `{}`");
pub const MISSING_FIELDS_X_ININITIALIZER: CodedMsg =
	CodedMsg::new(0x0013, "missing fields {} in initializer");
pub const NOT_ALL_TRAIT_ITEMS_IMPLEMENTED: CodedMsg =
	CodedMsg::new(0x0014, "not all trait items implemented, missing: {}");
pub const METHOD_NOT_A_MEMBER_OF_TRAIT: CodedMsg =
	CodedMsg::new(0x0015, "method `{}` is not a member of trait `{}`");
pub const X_NOT_IMPLEMENTED_FOR_TYPE: CodedMsg =
	CodedMsg::new(0x0016, "the {} `{}` is not implemented for `{}`");
pub const CANNOT_CAST_X_TO_Y: CodedMsg = CodedMsg::new(0x0017, "cannot cast `{}` to `{}`");
pub const SELF_TYPE_IS_ONLY_ALLOWED_IN_ASSOCIATED_CONTEXT: CodedMsg =
	CodedMsg::new(0x0018, "`Self` type is only allowed in associated context");
pub const SELF_PARAMETER_IS_ONLY_ALLOWED_IN_ASSOCIATED_FUN: CodedMsg = CodedMsg::new(
	0x0019,
	"self parameter is only allowed in associated function",
);
pub const DUPLICATE_ATTRIBUTE: CodedMsg = CodedMsg::new(0x001a, "duplicate attribute");
pub const ENTRY_FUNCTION_MUST_BE_PUBLIC: CodedMsg =
	CodedMsg::new(0x001b, "entry function must be public");
pub const INCOMPATIBLE_METHOD: CodedMsg =
	CodedMsg::new(0x001c, "method does not have the signature of the trait");
pub const USE_ASSOCIATED_FUNCTION_SYNTAX_INSTEAD: CodedMsg =
	CodedMsg::new(0x001d, "use associated function syntax instead: `{}`");
pub const UNREACHABLE_STATEMENT: CodedMsg = CodedMsg::new(0x001e, "unreachable statement");
pub const TYPE_NOT_SPECIFIED: CodedMsg = CodedMsg::new(0x001f, "type not specified");
pub const ASSOCIATED_FUNCTION_IN_X_WITHOUT_BODY: CodedMsg =
	CodedMsg::new(0x0020, "associated function in `{}` without body");
pub const AMBIGUOUS_METHOD_CALL: CodedMsg = CodedMsg::new(0x0021, "ambiguous method call");
pub const CANNOT_CONVERT_TO_FLOAT: CodedMsg = CodedMsg::new(0x0022, "cannot convert to float");
pub const INVALID_SUFFIX_X_FOR_X_LITERAL: CodedMsg =
	CodedMsg::new(0x0023, "invalid suffix `{}` for {} literal");
pub const CANNOT_CONVERT_TO_CHAR: CodedMsg = CodedMsg::new(0x0024, "cannot convert to char");
pub const RETURN_OUTSIDE_OF_FUNCTION: CodedMsg =
	CodedMsg::new(0x0025, "`return` outside of function");
pub const CONTINUE_OUTSIDE_OF_LOOP: CodedMsg = CodedMsg::new(0x0026, "`continue` outside of loop");
pub const BREAK_OUTSIDE_OF_LOOP: CodedMsg = CodedMsg::new(0x0027, "`break` outside of loop");
pub const FIXED_VALUE_CANNOT_BE_EVALUATED: CodedMsg =
	CodedMsg::new(0x0028, "the fixed value cannot be evaluated");
pub const GLOBAL_VARIABLES_CAN_ONLY_BE_CONSTANT: CodedMsg =
	CodedMsg::new(0x0029, "global variables can only be constant");
pub const REQUIRES_UNSAFE_BLOCK: CodedMsg = CodedMsg::new(0x002a, "requires unsafe block");
pub const TYPE_X_DOES_NOT_HAVE_A_GENERIC: CodedMsg =
	CodedMsg::new(0x002b, "type `{}` does not have a generic");
pub const X_IN_PATHS_CAN_ONLY_BE_USED_IN_START_POSITION: CodedMsg =
	CodedMsg::new(0x002c, "`{}` in paths can only be used in start position");
pub const THE_ADDRESS_SPACE_MUST_BE_SPECIFIED: CodedMsg =
	CodedMsg::new(0x002d, "the address space must be specified");
pub const THERE_ARE_NO_ADDRESS_SPACES_IN_THIS_DIALECT: CodedMsg =
	CodedMsg::new(0x002e, "there are no address spaces in this dialect");
pub const THE_ADDRESS_SPACE_X_WAS_NOT_FOUND_IN_THIS_TARGET: CodedMsg = CodedMsg::new(
	0x002f,
	"the address space `{}` was not found in this target",
);
pub const MUTABLE_VARIABLES_NOT_ALLOWED_IN_DIALECT: CodedMsg = CodedMsg::new(
	0x0030,
	"mutable variables (`var`) are not allowed in this dialect; use immutable `let`",
);
pub const POINTERS_NOT_ALLOWED_IN_DIALECT: CodedMsg = CodedMsg::new(
	0x0031,
	"pointers and references are not allowed in this dialect",
);
pub const FLOATS_NOT_ALLOWED_IN_DIALECT: CodedMsg = CodedMsg::new(
	0x0032,
	"floating-point types and literals are not allowed in this dialect",
);
pub const GENERIC_X_REQUIRES_TYPE_ARGUMENTS: CodedMsg = CodedMsg::new(
	0x0033,
	"`{}` needs type arguments, and they do not follow from how it is used",
);
pub const X_IS_NOT_GENERIC: CodedMsg =
	CodedMsg::new(0x0034, "`{}` is not generic and takes no type arguments");
pub const RECURSIVE_CALLS_NOT_ALLOWED_IN_DIALECT: CodedMsg = CodedMsg::new(
	0x0035,
	"recursive calls are not allowed in this dialect: `{}` can call itself",
);
pub const RECURSIVE_TYPES_NOT_ALLOWED_IN_DIALECT: CodedMsg = CodedMsg::new(
	0x0036,
	"recursive types are not allowed in this dialect: `{}` contains itself",
);
pub const MUTABLE_REFERENCE_VARIABLES_NOT_ALLOWED_IN_DIALECT: CodedMsg = CodedMsg::new(
	0x0037,
	"a mutable variable (`var`) cannot hold a reference in this dialect; use `let`",
);
pub const REFERENCE_TO_REFERENCE_NOT_ALLOWED_IN_DIALECT: CodedMsg = CodedMsg::new(
	0x0038,
	"cannot take a reference to a reference in this dialect",
);
pub const GENERIC_PARAMETER_X_WITHOUT_DEFAULT_AFTER_DEFAULTS: CodedMsg = CodedMsg::new(
	0x0039,
	"generic parameter `{}` has no default but follows a parameter with one",
);
pub const GENERIC_DEFAULT_REFERS_TO_LATER_PARAMETER_X: CodedMsg = CodedMsg::new(
	0x003a,
	"a generic default can only use earlier parameters, not `{}`",
);
pub const GENERIC_VALUE_PARAMETER_X_CANNOT_HAVE_DEFAULT: CodedMsg = CodedMsg::new(
	0x003b,
	"value parameter `{}` cannot have a default; defaults are only for type parameters",
);
pub const GENERIC_TAKES_X_TO_X_ARGUMENTS_BUT_X_WERE_SUPPLIED: CodedMsg = CodedMsg::new(
	0x003c,
	"generic takes {} to {} type arguments but {} were supplied",
);
pub const UNKNOWN_LANG_ITEM_X: CodedMsg = CodedMsg::new(0x003d, "unknown lang item `{}`");
pub const LANG_ITEM_X_IS_ALREADY_BOUND: CodedMsg =
	CodedMsg::new(0x003e, "lang item `{}` is already bound");
pub const LANG_ITEM_X_MUST_BE_BOUND_TO_X: CodedMsg =
	CodedMsg::new(0x003f, "lang item `{}` must be bound to {}");
pub const LANG_EXPECTS_A_STRING: CodedMsg = CodedMsg::new(
	0x0040,
	"`lang` expects a string, e.g. `![lang = \"type::i32\"]`",
);
pub const USING_X_NEEDS_A_TYPE: CodedMsg = CodedMsg::new(
	0x0041,
	"`using {}` needs a type; only a `![lang]` built-in type can leave it out",
);
pub const LANG_ITEM_X_HAS_NO_BUILTIN_TYPE: CodedMsg = CodedMsg::new(
	0x0042,
	"lang item `{}` has no built-in type; give the `using` a type",
);
pub const LANG_ITEM_X_IS_NOT_BOUND: CodedMsg = CodedMsg::new(
	0x0043,
	"lang item `{}` is not bound; `core` must declare it with `![lang]`",
);
pub const LANG_OPERATION_X_CANNOT_BE_CALLED: CodedMsg = CodedMsg::new(
	0x0044,
	"lang operation `{}` has no body and cannot be called directly",
);
pub const FUNCTION_WITHOUT_BODY_MUST_BE_C_OR_LANG: CodedMsg = CodedMsg::new(
	0x0045,
	"a function without a body must be `![C]` or bound with `![lang]`",
);
pub const DERIVE_EXPECTS_A_LIST_OF_TRAITS: CodedMsg = CodedMsg::new(
	0x0046,
	"`derive` expects a list of traits, e.g. `![derive(PartialEq)]`",
);
pub const DERIVE_NEEDS_A_TYPE_WITH_OPERATIONS: CodedMsg = CodedMsg::new(
	0x0047,
	"`derive` of a trait with methods needs a type with built-in operations: an integer, float, `bool`, `char`, raw pointer, `enum`, `flags` or `struct`",
);
pub const X_CANNOT_BE_DERIVED_FOR_X_NO_OPERATION_X: CodedMsg = CodedMsg::new(
	0x0048,
	"`{}` cannot be derived for `{}`: there is no operation `{}`",
);
pub const POSITIONAL_PARAMETER_X_AFTER_NAMED: CodedMsg = CodedMsg::new(
	0x0049,
	"parameter `{}` comes after a named parameter; positional parameters come first",
);
pub const NO_NAMED_PARAMETER_X: CodedMsg =
	CodedMsg::new(0x004a, "the function has no named parameter `{}`");
pub const NAMED_ARGUMENT_X_GIVEN_TWICE: CodedMsg =
	CodedMsg::new(0x004b, "named argument `{}` is given more than once");
pub const MISSING_NAMED_ARGUMENT_X: CodedMsg = CodedMsg::new(
	0x004c,
	"missing named argument `{}`; only a parameter of type `?T` may be left out",
);
pub const PARAMETER_X_MUST_BE_GIVEN_BY_NAME: CodedMsg =
	CodedMsg::new(0x004d, "parameter `{}` must be given by name: `{}: ...`");
pub const POSITIONAL_ARGUMENT_AFTER_NAMED: CodedMsg = CodedMsg::new(
	0x004e,
	"a positional argument cannot come after named arguments",
);
pub const X_IS_NOT_A_PROPERTY_ACCESSOR: CodedMsg = CodedMsg::new(
	0x004f,
	"`{}` is not a property accessor; expected `get` or `set`",
);
pub const PROPERTY_ACCESSOR_X_DEFINED_TWICE: CodedMsg =
	CodedMsg::new(0x0050, "property accessor `{}` is defined more than once");
pub const GETTER_TAKES_ONLY_SELF: CodedMsg = CodedMsg::new(0x0051, "a getter takes only `self`");
pub const SETTER_TAKES_SELF_AND_ONE_VALUE: CodedMsg =
	CodedMsg::new(0x0052, "a setter takes `self` and one value");
pub const NO_PROPERTY_X: CodedMsg = CodedMsg::new(0x0053, "no property named `{}`");
pub const PROPERTY_X_HAS_NO_SETTER: CodedMsg =
	CodedMsg::new(0x0054, "property `{}` has no setter; it can only be read");
pub const PROPERTY_X_HAS_NO_GETTER: CodedMsg = CodedMsg::new(
	0x0055,
	"property `{}` has no getter; it can only be assigned",
);
pub const PROPERTY_IS_NOT_A_PLACE: CodedMsg = CodedMsg::new(
	0x0056,
	"a property is a value, not a place; only `x.:name` and `x.:name = value` are allowed",
);
pub const WILDCARD_OUTSIDE_PATTERN: CodedMsg =
	CodedMsg::new(0x0057, "`_` is only allowed in a pattern");
pub const MATCH_DOES_NOT_COVER_X: CodedMsg = CodedMsg::new(
	0x0058,
	"the match does not cover every value of `{}`; add a `_` arm",
);
pub const CASE_X_CARRIES_X_VALUES_PATTERN_HAS_X: CodedMsg = CodedMsg::new(
	0x0059,
	"case `{}` carries {} values, but the pattern has {}",
);
pub const X_HAS_NO_PRESENT_CASE: CodedMsg = CodedMsg::new(
	0x005a,
	"`{}` has no case bound to `case::some` or `case::ok`, so `?` and `!!` cannot be used on it",
);
pub const CANNOT_RETURN_CASE_X_FROM_X: CodedMsg = CodedMsg::new(
	0x005b,
	"`?` cannot return `{}` from a function that returns `{}`",
);
pub const X_PATTERN_CANNOT_DESTRUCTURE_X: CodedMsg =
	CodedMsg::new(0x005c, "{} pattern cannot destructure `{}`");
pub const X_HAS_X_VALUES_PATTERN_HAS_X: CodedMsg =
	CodedMsg::new(0x005d, "`{}` has {} values, but the pattern has {}");
pub const X_IS_NOT_SUPPORTED_YET: CodedMsg = CodedMsg::new(0x005f, "{} is not supported yet");
pub const REST_ONLY_ONCE_INSIDE_A_LIST: CodedMsg = CodedMsg::new(
	0x005e,
	"`..` is only allowed once, inside a tuple or array pattern",
);
pub const LANG_TYPE_X_MUST_BE_X: CodedMsg = CodedMsg::new(0x0060, "`{}` must be bound to {}");
pub const X_NEEDS_A_SCALAR_ELEMENT_FOUND_X: CodedMsg = CodedMsg::new(
	0x0061,
	"`{}` needs an integer, float or `bool` element, found `{}`",
);
pub const LANG_OPERATION_X_DOES_NOT_APPLY_TO_X: CodedMsg =
	CodedMsg::new(0x0062, "lang operation `{}` does not apply to `{}`");
pub const ATTRIBUTE_X_EXPECTS_X: CodedMsg = CodedMsg::new(0x0063, "attribute `{}` expects {}");
pub const UNKNOWN_BUILTIN_X: CodedMsg = CodedMsg::new(0x0064, "unknown built-in `{}`");
pub const PIPELINE_ATTRIBUTES_ONLY_ON_SHADER_ENTRY_POINTS: CodedMsg = CodedMsg::new(
	0x0065,
	"pipeline attributes are only allowed on the parameters and result of a shader entry point",
);
pub const PIPELINE_VALUE_NEEDS_ONE_KIND: CodedMsg = CodedMsg::new(
	0x0066,
	"a pipeline value needs exactly one of `loc`, `builtin`, `push_constant` or `group` and `binding`",
);
pub const SHADER_PARAMETER_X_NEEDS_A_PIPELINE_ATTRIBUTE: CodedMsg = CodedMsg::new(
	0x0067,
	"parameter `{}` of a shader entry point needs `loc`, `builtin`, `push_constant` or `group` and `binding`",
);
pub const SHADER_RESULT_NEEDS_A_PIPELINE_ATTRIBUTE: CodedMsg = CodedMsg::new(
	0x0068,
	"the result of a shader entry point needs `loc` or `builtin`, or must be a struct whose fields have them",
);
pub const X_IS_NOT_AVAILABLE_IN_X_SHADERS: CodedMsg =
	CodedMsg::new(0x0069, "`{}` is not available in {} shaders");
pub const PIPELINE_VALUE_X_IS_USED_TWICE: CodedMsg = CodedMsg::new(
	0x006a,
	"`{}` is used twice among the {} of a shader entry point",
);
pub const TYPE_X_CANNOT_BE_X: CodedMsg = CodedMsg::new(0x006b, "type `{}` cannot be {}");
pub const BUILTIN_X_IS_NOT_X_OF_X_SHADERS: CodedMsg =
	CodedMsg::new(0x006c, "built-in `{}` is not {} of {} shaders");
pub const BUILTIN_X_HAS_TYPE_X: CodedMsg = CodedMsg::new(0x006d, "built-in `{}` has type `{}`");
pub const X_NEEDS_A_TEXEL_FORMAT_FOUND_X: CodedMsg = CodedMsg::new(
	0x006e,
	"`{}` needs a texel format of `core::gpu::format`, found `{}`",
);
pub const WORKGROUP_MEMORY_X: CodedMsg = CodedMsg::new(0x006f, "`![workgroup]` memory {}");
pub const MODULE_VARIABLE_NEEDS_A_VALUE: CodedMsg =
	CodedMsg::new(0x0070, "a module variable needs a value");
pub const USE_OF_MOVED_VALUE: CodedMsg = CodedMsg::new(0x0071, "use of moved value `{}`");
pub const LINEAR_VALUE_NOT_CONSUMED: CodedMsg =
	CodedMsg::new(0x0072, "linear value `{}` cannot be dropped automatically");
pub const LINEAR_CANNOT_IMPL_X: CodedMsg =
	CodedMsg::new(0x0073, "`![linear]` type cannot implement `{}`");
pub const COPY_AND_DROP_CONFLICT: CodedMsg =
	CodedMsg::new(0x0074, "type cannot implement both `Copy` and `Drop`");
pub const BORROW_CONFLICT: CodedMsg = CodedMsg::new(
	0x0075,
	"cannot borrow `{}` as {} because it is already borrowed as {}",
);
pub const CANNOT_USE_BORROWED: CodedMsg =
	CodedMsg::new(0x0076, "cannot {} `{}` because it is borrowed");
pub const RETURN_REF_TO_LOCAL: CodedMsg =
	CodedMsg::new(0x0077, "cannot return reference to local variable `{}`");
pub const RETURN_LIFETIME_MISMATCH: CodedMsg = CodedMsg::new(
	0x0078,
	"returned reference does not match declared lifetime `{}`",
);
pub const UNKNOWN_LIFETIME_PARAM: CodedMsg =
	CodedMsg::new(0x0079, "unknown lifetime parameter `@{}`");
pub const LIFETIME_PARAM_NOT_A_REF: CodedMsg = CodedMsg::new(
	0x007a,
	"parameter `{}` has no reference lifetime to borrow from",
);
pub const CANNOT_MOVE_OUT_OF_REF: CodedMsg = CodedMsg::new(
	0x007b,
	"cannot move out of `{}` which is behind a reference",
);
pub const CANNOT_MOVE_OUT_OF_DROP: CodedMsg = CodedMsg::new(
	0x007c,
	"cannot move out of `{}` because its type implements `Drop`",
);
pub const CANNOT_MUTATE_BEHIND_SHARED_REF: CodedMsg = CodedMsg::new(
	0x007d,
	"cannot {} `{}` because it is behind a `&` reference",
);
pub const BORROWED_VALUE_DOES_NOT_LIVE_LONG_ENOUGH: CodedMsg =
	CodedMsg::new(0x007e, "`{}` does not live long enough");
pub const PARTIAL_BORROW_REQUIRES_STRUCT: CodedMsg = CodedMsg::new(
	0x007f,
	"partial borrow `&{{...}}` can only be used on a struct type",
);
pub const PARTIAL_BORROW_DUPLICATE_FIELD: CodedMsg = CodedMsg::new(
	0x0080,
	"field `{}` is listed more than once in partial borrow",
);
pub const PARTIAL_BORROW_FIELD_NOT_INCLUDED: CodedMsg =
	CodedMsg::new(0x0081, "field `{}` is not included in this partial borrow");
pub const PARTIAL_BORROW_CANNOT_DEREF_WHOLE: CodedMsg = CodedMsg::new(
	0x0082,
	"cannot dereference whole struct through a partial borrow; access its fields directly",
);
pub const PARTIAL_BORROW_TOO_MANY_FIELDS: CodedMsg = CodedMsg::new(
	0x0083,
	"partial borrow cannot reference field `{}` beyond field index 63",
);
pub const DYN_REQUIRES_TRAIT: CodedMsg =
	CodedMsg::new(0x0084, "`dyn` can only be used with a `trait`, found `{}`");
pub const TRAIT_NOT_DYN_COMPATIBLE: CodedMsg = CodedMsg::new(
	0x0085,
	"trait `{}` cannot be used as `dyn` because method `{}` is not dyn-compatible",
);
pub const SAM_REQUIRES_TRAIT: CodedMsg = CodedMsg::new(
	0x0086,
	"parenthesized syntax can only be used on a `trait`, found `{}`",
);
pub const TRAIT_NOT_SAM: CodedMsg = CodedMsg::new(
	0x0087,
	"trait `{}` has {} methods; parenthesized syntax requires a single-abstract-method trait",
);
pub const SAM_RECEIVER_MISMATCH: CodedMsg = CodedMsg::new(
	0x0088,
	"incompatible receiver `{}` for trait `{}` method `{}`",
);
pub const POLY_MUT_REQUIRES_MUT_OR_POLY_PLACE: CodedMsg = CodedMsg::new(
	0x0089,
	"`&?uniq` requires a mutable place or a `&?uniq` reference",
);
pub const VSCALE_CANNOT_EXIST_IN_X: CodedMsg =
	CodedMsg::new(0x0090, "scalable vector `[T *]` cannot be used in {}");
pub const VSCALE_NO_STATIC_SIZE: CodedMsg = CodedMsg::new(
	0x0091,
	"`{}` cannot be called on scalable vector `{}` whose lane count is target-dependent",
);
pub const SIMD_REQUIRES_SCALAR_ELEMENT: CodedMsg = CodedMsg::new(
	0x0092,
	"SIMD vector element must be a scalar integer, float, or `bool`, found `{}`",
);
pub const SIMD_INVALID_OP: CodedMsg = CodedMsg::new(
	0x0093,
	"SIMD operation `{}` is not valid for vector type `{}`",
);
pub const REPEATED_VALUE_IS_NOT_COPY: CodedMsg =
	CodedMsg::new(0x0094, "a repeated value must be `Copy`");
pub const IMPL_FOR_A_REFERENCE_X: CodedMsg = CodedMsg::new(
	0x0095,
	"an impl cannot be for the reference `{}`; write it for the type and take `&self` or `&uniq self`",
);
pub const OPEN_RECEIVER_IS_WRITTEN_SELF: CodedMsg = CodedMsg::new(
	0x0096,
	"the receiver of a trait in a `generic<self>` block is written `self`; each impl chooses it",
);
pub const OPEN_RECEIVER_NEEDS_ONE_METHOD: CodedMsg = CodedMsg::new(
	0x0097,
	"a trait in a `generic<self>` block has exactly one method",
);
pub const RECEIVER_PARAMETER_IS_ONLY_FOR_TRAITS: CodedMsg =
	CodedMsg::new(0x0098, "a `generic<self>` block can only hold traits");
pub const SAM_RECEIVER_IS_MISSING: CodedMsg = CodedMsg::new(
	0x0099,
	"the receiver is missing: write `{}` first between the parentheses of `{}`",
);
pub const UNSIZED_X_CANNOT_BE_SELF: CodedMsg = CodedMsg::new(
	0x009a,
	"`{}` has no size, so a method cannot take it as `self`; use `&self` or `&uniq self`",
);
pub const FILE_IS_NOT_UTF8: CodedMsg = CodedMsg::new(0x009b, "file is not valid UTF-8");
pub const MODULE_X_LOADS_ITSELF: CodedMsg = CodedMsg::new(
	0x009c,
	"module `{}` loads a file that is already being loaded",
);
pub const CANNOT_READ_FILE_X: CodedMsg = CodedMsg::new(0x009d, "cannot read file `{}`: {}");
pub const CANNOT_MOVE_OUT_OF_UNKNOWN_INDEX: CodedMsg = CodedMsg::new(
	0x009e,
	"cannot move out of `{}` at an index that is not constant",
);
pub const CANNOT_MOVE_OUT_OF_GLOBAL: CodedMsg =
	CodedMsg::new(0x009f, "cannot move out of the global `{}`");
pub const CANNOT_FIND_LOOP_LABEL_X: CodedMsg =
	CodedMsg::new(0x00a0, "cannot find a loop labeled `{}` around this");
pub const INDEX_X_IS_OUT_OF_BOUNDS_OF_X: CodedMsg = CodedMsg::new(
	0x00a1,
	"index {} is out of bounds for an array of {} elements",
);
pub const X_IS_PRIVATE: CodedMsg = CodedMsg::new(0x00a2, "`{}` is private");
pub const MORE_THAN_ONE_TRAIT_OF_X_HAS_X: CodedMsg = CodedMsg::new(
	0x00a3,
	"more than one trait of `{}` has an associated type `{}`",
);
pub const ASSOCIATED_TYPE_BORROWS_FROM_SELF: CodedMsg = CodedMsg::new(
	0x00a4,
	"what is returned borrows from `self`, but an associated type is the same for every borrow of it",
);
pub const DYN_X_LEAVES_X_OPEN: CodedMsg = CodedMsg::new(
	0x00a6,
	"`dyn {}` does not say what the associated type `{}` is; only what its one method returns can, as in `dyn Trait(&self) -> i32`",
);
pub const UNKNOWN_ESCAPE_X: CodedMsg = CodedMsg::new(
	0x00a8,
	"`{}` does not start an escape; write `\\\\` for a backslash",
);
pub const X_IS_NOT_A_VALUE_HERE: CodedMsg = CodedMsg::new(
	0x00a9,
	"the function `{}` can only be called: it is built in, or the target has no function pointers",
);
pub const TYPE_OF_CLOSURE_PARAMETER_IS_NOT_KNOWN: CodedMsg = CodedMsg::new(
	0x00aa,
	"the type of this parameter is not known here; write it, `|x: T|`",
);
pub const CLOSURE_WITH_RET_NEEDS_ITS_TYPE: CodedMsg = CodedMsg::new(
	0x00ab,
	"a closure with `ret` has to say what it returns, `|x| -> T { .. }`",
);
pub const CLOSURE_USING_X_IS_NOT_A_FUN: CodedMsg = CodedMsg::new(
	0x00ac,
	"a closure that uses `{}` of the function around it is not a `fun` value",
);
pub const CLOSURE_CANNOT_USE_SELF_HERE: CodedMsg = CodedMsg::new(
	0x00ad,
	"a closure in a default method of a generic trait cannot use a value of the type `Self`",
);
pub const TEST_IS_NOT_A_PLAIN_FUNCTION: CodedMsg = CodedMsg::new(
	0x00ae,
	"`![test]` is only for functions of a module, without parameters, result and generics",
);
pub const ENTRY_TAKES_NOTHING_AND_GIVES_A_CODE: CodedMsg = CodedMsg::new(
	0x00b0,
	"the `![entry]` function takes nothing and gives nothing or an `i32`, the exit code",
);
pub const LET_ONLY_BETWEEN_AND: CodedMsg =
	CodedMsg::new(0x00b1, "`let` as a condition stands alone or between `&&`");
pub const PATTERN_MAY_NOT_FIT_X: CodedMsg = CodedMsg::new(
	0x00b2,
	"this pattern does not fit every `{}`; add `else { .. }` after the value, or use `if let`",
);
pub const ELSE_OF_LET_HAS_TO_LEAVE: CodedMsg = CodedMsg::new(
	0x00b3,
	"the `else` of a `let` has to leave the block, as with `ret`, `break` or `continue`",
);
pub const ALTERNATIVES_BIND_OTHER_NAMES: CodedMsg = CodedMsg::new(
	0x00b4,
	"the patterns on both sides of `|` have to bind the same names",
);
pub const PATTERN_LEAVES_OUT_THE_FIELDS_X: CodedMsg = CodedMsg::new(
	0x00b5,
	"the pattern leaves out {}; write `..` for the fields it does not look at",
);
pub const ARGUMENT_MUST_BE_CONSTANT: CodedMsg = CodedMsg::new(
	0x00b7,
	"this argument is a part of the instruction and must be written as a constant",
);
pub const REFERENCE_TO_LAYOUT_X_KEPT_AS_X: CodedMsg = CodedMsg::new(
	0x00b8,
	"this reference is to memory with `{}`, and is kept where one to `{}` is expected",
);
pub const COLUMN_OF_ROW_MAJOR_MATRIX_HAS_NO_ADDRESS: CodedMsg = CodedMsg::new(
	0x00b9,
	"a column of a `row_major` matrix cannot be borrowed as `&uniq`",
);
pub const NOT_FOUND_CASE_X_IN_X: CodedMsg = CodedMsg::new(0x00b6, "`{}` is not a case of `{}`");
pub const TRAIT_X_HAS_ANOTHER_IMPL_FOR_X: CodedMsg =
	CodedMsg::new(0x00a7, "another impl of the trait `{}` already covers `{}`");
pub const X_NEEDS_INSTANCES_WITHOUT_END: CodedMsg = CodedMsg::new(
	0x00a5,
	"the generic function `{}` needs instances without end",
);
pub const INT_WIDTH_X_IS_NOT_BETWEEN_1_AND_128: CodedMsg =
	CodedMsg::new(0x008a, "integer width `{}` is not between 1 and 128");
pub const ATOMIC_ORDERING_MUST_BE_CONSTANT: CodedMsg = CodedMsg::new(
	0x008b,
	"the ordering of an atomic operation must be a constant",
);
pub const ORDERING_X_IS_NOT_VALID_FOR_X: CodedMsg =
	CodedMsg::new(0x008c, "ordering `{}` is not valid for {}");
pub const X_NEEDS_X_FOUND_X: CodedMsg = CodedMsg::new(0x008d, "`{}` needs {}, but found `{}`");
pub const VALUE_OF_X_IS_NOT_USED: CodedMsg =
	CodedMsg::new(0x00af, "the value of this block, of type `{}`, is not used");
pub const VALUE_MOVED_HERE: FmtMsg = FmtMsg::new("value moved here");
pub const BORROW_OCCURS_HERE: FmtMsg = FmtMsg::new("borrow occurs here");
pub const BORROW_LATER_USED_HERE: FmtMsg = FmtMsg::new("borrow later used here");


// Non Coded Messages
pub const FILE_FINISHED: CodedMsg = CodedMsg::new_str("the file ends too early");
pub const X_IS_NEVER_CLOSED: CodedMsg = CodedMsg::new_str("this `{}` is never closed");
pub const EXPECTED_IDENTIFIER: CodedMsg = CodedMsg::new_str("expected identifier");
pub const EXPECTED_IDENTIFIER_AFTER: CodedMsg =
	CodedMsg::new_str("expected identifier after: `{}`");
pub const EXPECTED_BUT_FOUND: CodedMsg = CodedMsg::new_str("expected `{}`, but found `{}`");
pub const EXPECTED_BUT_FOUND2: CodedMsg =
	CodedMsg::new_str("expected `{}` or `{}`, but found `{}`");
pub const EXPECTED_BUT_FOUND3: CodedMsg =
	CodedMsg::new_str("expected `{}`, `{}` or `{}`, but found `{}`");
pub const EXPECTED_BUT_FOUND4: CodedMsg =
	CodedMsg::new_str("expected `{}`, `{}`, `{}` or `{}`, but found `{}`");
pub const UNKNOWN_KEYWORD: CodedMsg = CodedMsg::new_str("unknown keyword");
pub const UNKNOWN_PATTERN: CodedMsg = CodedMsg::new_str("unknown pattern");
pub const UNKNOWN_USE_STARTER: CodedMsg = CodedMsg::new_str("unknown use starter");
pub const UNKNOWN_USE_SEGMENT: CodedMsg = CodedMsg::new_str("unknown use segment");
pub const VISIBILITY_AFTER_ATTRIBUTE: CodedMsg =
	CodedMsg::new_str("a visibility modifier cannot appear after the attributes");
pub const DUPLICATE_IDENTIFIER: CodedMsg = CodedMsg::new_str("duplicate identifier");
pub const DID_YOU_MEAN: CodedMsg = CodedMsg::new_str("did you mean `{}`?");
pub const REMOVE_TYPE_ARGUMENTS_SAME_GENERIC: CodedMsg = CodedMsg::new_str(
	"remove the type arguments (items of the enclosing `generic` block already use its parameters)",
);
pub const USE_TURBOFISH_FOR_TYPE_ARGUMENTS: CodedMsg =
	CodedMsg::new_str("in expressions, type arguments are written with `::<...>`");
pub const WRITE_TYPE_ARGUMENTS: CodedMsg = CodedMsg::new_str("write its type arguments");
pub const CANNOT_USE_GENERIC_WITHOUT_SPECIALIZATION: CodedMsg =
	CodedMsg::new_str("cannot use generic type without specialization");
pub const YOU_MIGHT_HAVE_MEANT_TO_BREAK_THE_LOOP: CodedMsg =
	CodedMsg::new_str("you might have meant to break the loop");
pub const ICE_UNSUPPORTED_FEATURE: CodedMsg =
	CodedMsg::new_str("internal compiler error: unsupported feature");
pub const ICE_UNREACHABLE: CodedMsg = CodedMsg::new_str("internal compiler error: unreachable");
pub const FOLDER_X_NOT_FOUND: CodedMsg = CodedMsg::new_str("folder `{}` not found");
pub const X_IS_NOT_A_FOLDER: CodedMsg = CodedMsg::new_str("`{}` is not a folder");
pub const FOLDER_X_CAN_NOT_CREATED: CodedMsg = CodedMsg::new_str("folder `{}` can not created");
pub const GIT_REPO_CAN_NOT_CLONED: CodedMsg = CodedMsg::new_str("git repo can not cloned");
pub const TOOL_X_NOT_FOUND_IN_SYSTEM: CodedMsg = CodedMsg::new_str("tool `{}` not found in system");
pub const IT_CAN_NOT_BE_DEFINED_WITHIN_X: CodedMsg =
	CodedMsg::new_str("it cannot be defined within {}");
pub const COULD_NOT_DETERMINE_HOME_DIR: CodedMsg =
	CodedMsg::new_str("could not determine home directory (neither HOME nor USERPROFILE is set)");
pub const INVALID_GIT_REPO_URL: CodedMsg =
	CodedMsg::new_str("invalid git repository URL `{}`: cannot start with '-'");
pub const INVALID_GIT_SPECIFIER: CodedMsg =
	CodedMsg::new_str("invalid git branch/tag/rev `{}`: cannot start with '-'");
pub const REMOTE_DEPS_NOT_SUPPORTED: CodedMsg =
	CodedMsg::new_str("remote dependencies are not supported yet");
pub const TYPE_NOT_ARRAY: CodedMsg = CodedMsg::new_str("type is not a array");
pub const TYPE_NOT_STRUCT: CodedMsg = CodedMsg::new_str("type is not a struct");
pub const EXPECTED_WORD: CodedMsg = CodedMsg::new_str("expected word");
pub const EXPECTED_KIND2: CodedMsg = CodedMsg::new_str("expected `{}` or `{}`, but found `{}`");
pub const INVALID_VALUE: CodedMsg = CodedMsg::new_str("invalid value: `{}`");
pub const DUPLICATED_VALUE: CodedMsg = CodedMsg::new_str("duplicated value");
pub const CANNOT_CONVERT_FLOAT: CodedMsg = CodedMsg::new_str("cannot convert to float");
pub const CANNOT_CONVERT_INTEGER: CodedMsg = CodedMsg::new_str("cannot convert to integer");
pub const EMPTY_IMPORT_PATH: CodedMsg = CodedMsg::new_str("empty import path");
pub const CANNOT_USE_SUPER_AT_ROOT: CodedMsg =
	CodedMsg::new_str("cannot use `super` at the root module");
pub const EXPECTED_MODULE_FOR_GLOB: CodedMsg =
	CodedMsg::new_str("expected a module for glob import");
pub const EXPECTED_MODULE_IN_PATH: CodedMsg = CodedMsg::new_str("expected module in import path");
pub const MODULE_SCOPE_NOT_FOUND: CodedMsg = CodedMsg::new_str("module scope not found");
pub const YOU_CAN_DELETE_THIS_DIRECTLY: CodedMsg =
	CodedMsg::new_str("you can delete this directly");


// Label
pub const CANNOT_ASSIGN_TO_THIS_EXPRESSION: FmtMsg =
	FmtMsg::new("cannot assign to this expression");
pub const FIRST_DEFINITION_HERE: FmtMsg = FmtMsg::new("first definition is here");
pub const DEFINED_HERE: FmtMsg = FmtMsg::new("defined here");
pub const X_DEFINED_HERE: FmtMsg = FmtMsg::new("`{}` defined here");
pub const CONFLICTING_DEFINITION: FmtMsg = FmtMsg::new("conflicting definition");
pub const ONLY_ONE_DEFINITION_REMAIN: FmtMsg = FmtMsg::new("only one definition may remain");
pub const NOT_FOUND_IN: FmtMsg = FmtMsg::new("not found in `{}`");
pub const NOT_FOUND_IN_OR2: FmtMsg = FmtMsg::new("not found in `{}` or `{}`");
pub const YOU_SAID: FmtMsg = FmtMsg::new("you said `{}`");
pub const EXPECTED_X: FmtMsg = FmtMsg::new("expected `{}`");
pub const X_ARGUMENTS_ARE_MISSING: FmtMsg = FmtMsg::new("{} arguments are missing");
pub const MISSING_IN_IMPLEMENTATION: FmtMsg = FmtMsg::new("missing {} in implementation");
pub const NOT_A_MEMBER_OF_TRAIT: FmtMsg = FmtMsg::new("not a member of trait `{}`");
pub const CANNOT_CAST: FmtMsg = FmtMsg::new("cannot cast");
pub const UNEXPECTED_PARAMETER: FmtMsg = FmtMsg::new("unexpected parameter:  `{}`");
pub const ARGUMENT_X_IS_MISSING: FmtMsg = FmtMsg::new("argument `{}` is missing");
pub const ICE_MESSAGE: FmtMsg = FmtMsg::new("ICE: {}");
pub const ICE_EXPECTED_BUT_FOUND: FmtMsg = FmtMsg::new("ICE: expected `{}`, but found `{}`");
pub const ERROR_X: FmtMsg = FmtMsg::new("error: {}");
pub const WRITE_AS_A_FLOAT: FmtMsg =
	FmtMsg::new("a number without a point is an integer; write it as `2.0`");
pub const READ_THE_REFERENCE: FmtMsg =
	FmtMsg::new("this is a reference; `.^` is the value it refers to, as in `x.^`");
pub const TAKE_A_REFERENCE: FmtMsg = FmtMsg::new("`.{}` takes a reference, as in `x.{}`");
pub const NUMBERS_ARE_NOT_CONVERTED: FmtMsg =
	FmtMsg::new("numbers are converted only where it is written, as in `x as {}`");
pub const ASSIGN_THROUGH_THE_REFERENCE: FmtMsg =
	FmtMsg::new("to change the value the reference refers to, write `x.^ = ..`");
pub const VALUE_IS_HERE: FmtMsg = FmtMsg::new("value is here");
pub const THIS_WILL_BE_IGNORED: FmtMsg = FmtMsg::new("this will be ignored");
