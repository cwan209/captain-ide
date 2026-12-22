; GraphQL schemas and queries. gpui-kit ships the grammar with an empty query, so this one is ours.
; The patterns do not overlap, so their order does not matter.

(comment) @comment
(description) @comment
(value (string_value) @string)

(field_definition (name) @property)
(input_value_definition (name) @property)
(field (name) @property)
(alias (name) @property)
(argument (name) @property)
(object_field (name) @property)

(named_type (name) @type)
(scalar_type_definition (name) @type)
(object_type_definition (name) @type)
(interface_type_definition (name) @type)
(union_type_definition (name) @type)
(enum_type_definition (name) @type)
(input_object_type_definition (name) @type)

(operation_definition (name) @function)
(fragment_name) @function
(directive) @attribute
(variable) @variable.special
(enum_value) @constant

(int_value) @number
(float_value) @number
(boolean_value) @boolean
(null_value) @constant

[
  "query" "mutation" "subscription" "fragment" "on"
  "schema" "scalar" "type" "interface" "union" "enum" "input" "directive"
  "extend" "implements"
] @keyword
