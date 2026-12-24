; Luau colours for the script editor. The first rule that matches wins, so general rules come last.

(function_declaration "end" @keyword)
(function_definition "end" @keyword)
["local" "function" "type" "export" "typeof" "and" "or" "not"] @keyword
["return" "if" "then" "elseif" "else" "for" "in" "do" "while" "repeat" "until" "end"] @label
[(break_statement) (continue_statement)] @label

(function_call name: (identifier) @function)
(function_call name: (dot_index_expression field: (identifier) @function))
(method_index_expression method: (identifier) @function)
(function_declaration name: (identifier) @function)
(function_declaration name: (dot_index_expression field: (identifier) @function))

((identifier) @type
  (#any-of? @type "Vector2" "Vector3" "Vector2int16" "Vector3int16" "CFrame" "UDim" "UDim2" "Color3" "BrickColor" "Instance" "Enum" "TweenInfo" "Ray" "RaycastParams" "OverlapParams" "Region3" "Rect" "NumberRange" "NumberSequence" "NumberSequenceKeypoint" "ColorSequence" "ColorSequenceKeypoint" "PhysicalProperties" "Random" "DateTime" "Font" "Axes" "Faces" "math" "string" "table" "coroutine" "task" "bit32" "buffer" "utf8" "os" "debug"))
((identifier) @variable.special
  (#any-of? @variable.special "self" "game" "workspace" "script" "plugin" "shared" "_G" "_VERSION"))

; In this grammar "type" also covers ordinary names, so only the places a type can stand are listed.
(type_definition name: (identifier) @type)
(variable_list ":" . (identifier) @type)
(parameter ":" . (identifier) @type)
(object_type ":" . (identifier) @type)
(function_declaration ":" . (identifier) @type)
(function_definition ":" . (identifier) @type)
(optional_type (identifier) @type)
(generic_type (identifier) @type)
(builtin_type) @type

((identifier) @constant (#match? @constant "^[A-Z][A-Z_0-9]+$"))

(parameter . (identifier) @variable)
(field name: (identifier) @property)
(dot_index_expression field: (identifier) @property)
(object_type (identifier) @property)

["+" "-" "*" "/" "%" "^" "#" "==" "~=" "<=" ">=" "<" ">" "=" "&" "|" "?" "//" ".."
 "+=" "-=" "*=" "/=" "%=" "^=" "..=" "//="] @operator
[";" ":" "::" "," "." "->"] @punctuation.delimiter
["(" ")" "[" "]" "{" "}"] @punctuation.bracket

(escape_sequence) @string.escape
(comment) @comment
(hash_bang_line) @comment
(string) @string
(number) @number
[(true) (false) (nil)] @boolean
(vararg_expression) @variable.special

(identifier) @variable
