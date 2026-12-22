; Terraform and other HCL files. The grammar's crate ships no query, so this one is ours.
; The patterns do not overlap, so their order does not matter.

(comment) @comment

(block . (identifier) @keyword)

(attribute (identifier) @property)

(object_elem
  key: (expression (variable_expr (identifier) @property)))

(function_call (identifier) @function)

(bool_lit) @boolean
(null_lit) @constant
(numeric_lit) @number

(string_lit) @string
(quoted_template (quoted_template_start) @string)
(quoted_template (quoted_template_end) @string)
(quoted_template (template_literal) @string)
(heredoc_template (template_literal) @string)
(heredoc_identifier) @label

[
  (template_interpolation_start)
  (template_interpolation_end)
  (template_directive_start)
  (template_directive_end)
] @punctuation.special

[ "for" "in" "if" "else" "endfor" "endif" ] @keyword
