# Control Flow

Hale provides `if`/`else` branches, exhaustive `match` expressions, `while` loops, and `for` range/collection loops. Both `if` and `match` are expressions that can return values directly when all arms produce the same type.

```hale
fn classify(n: Int) -> String {
    return match {
        n < 0   -> "negative",
        n == 0  -> "zero",
        n < 10  -> "small",
        else    -> "large",
    };
}

fn main() {
    for i in 0..=3 {
        let parity = if i % 2 == 0 { "even" } else { "odd" };
        println(f"{i}: {parity} ({classify(i)})");
    }
}
```

## Control-Flow Summary

| Construct | Syntax | Can Produce a Value? | Key Rules |
|---|---|---|---|
| Conditional | `if cond { ... } else { ... }` | Yes (when `else` is present) | Both arms must have the same type in expression position |
| Value match | `match expr { pat -> res, _ -> def }` | Yes | Must be exhaustive; `_` is the wildcard pattern; `p1 \| p2 -> res` matches either |
| Condition match | `match { c1 -> r1, else -> def }` | Yes | Evaluates boolean guards top-to-bottom; `else` is the catch-all |
| One-pattern test | `if let P = expr { ... } else { ... }` | Yes (when `else` is present) | A two-arm `match`; `P`'s names are in scope in the first block only |
| Bind or leave | `let P = expr else { ... };` | No | `P`'s names are bound after the statement; the `else` block must leave (`return`, `fail`, `break`, `continue`) |
| Conditional loop | `while cond { ... }` | No (`()`) | Use `while true { ... }` for unbounded loops; exit with `break;` |
| Iterator loop | `for x in 0..n { ... }` | No (`()`) | `a..b` is half-open (`[a, b)`); `a..=b` is inclusive (`[a, b]`); a range's bounds are `Int`s, and `x` is an `Int` |
| Block expression | `{ stmt; expr }` | Yes (if final expression omits `;`) | Final expression without `;` becomes the block's value |

## `if` / `else`

`if` branches on a `Bool` condition and chains with `else if` and `else`:

```hale,fragment
if score >= 90 {
    println("A");
} else if score >= 80 {
    println("B");
} else {
    println("C");
}
```

### `if` as an Expression

When an `if` has an `else` branch and both branches evaluate to the same type, it can be used as an expression:

```hale,fragment
let grade = if score >= 90 { "A" } else { "B" };

let band = if score >= 90 {
    if score >= 97 { "A+" } else { "A" }
} else {
    "B"
};
```

> [!NOTE]
> When an `if` condition ends in a bare identifier, an **empty** `{ }` body (`if done { }`) is parsed as a struct literal `done { }`, even if the braces contain a comment. If you need an empty branch body, parenthesize the condition: `if (done) { }`.

## `while` and `for` Loops

Use `while` to repeat a block while a condition holds, or `while true` for an explicit loop terminated by `break;`:

```hale,fragment
let mut i = 0;
while i < 5 {
    println(i);
    i = i + 1;
}

let mut n = 0;
while true {
    n = n + 1;
    if n >= 3 { break; }
}
```

Inside any loop, `break;` exits the innermost loop immediately, and `continue;` skips to the next iteration.

Use `for` to iterate over integer ranges or collections (covered in [Collections](../everyday/collections.md)):

```hale,fragment
for i in 0..5 {
    println(i);            // 0, 1, 2, 3, 4 (exclusive upper bound)
}

for i in 0..=5 {
    println(i);            // 0, 1, 2, 3, 4, 5 (inclusive upper bound)
}
```

To take a text apart, loop over one of the text sources, `std::str::split(s, sep)`, `std::str::lines(s)` or `std::str::words(s)` (covered in [Strings](strings.md)). A `String` itself is not something to loop over: `for c in s` is refused, since a part could be a byte, a character, a line or a word.

```hale,fragment
for line in std::str::lines("a=1\nb=2\n") {
    println(line);         // a=1, b=2
}
```

## Pattern Matching (`match`)

`match` compares a value against a list of patterns using `->` arms and runs the first matching arm:

```hale
fn describe(n: Int) -> String {
    return match n {
        0 -> "zero",
        1 -> "one",
        _ -> "many",
    };
}
```

- **Exhaustiveness:** Every `match` is checked for exhaustiveness at compile time. Matching a `Bool` requires both `true` and `false`; matching an `enum` or set type ([Records & Data](../everyday/records.md)) requires covering every variant; matching open-ended types (`Int`, `String`) requires a `_` wildcard arm. Because `match` is exhaustive, a function can end with a `match` statement whose arms all `return`.
- **Statement vs. expression:** `match` works as both a statement and an expression. Arms can be single expressions or `{ ... }` blocks (block-bodied arms still take a trailing comma). In expression position every arm's value has one type: a block arm's value is its final expression, and a block arm with none produces no value, so `match c { 1 -> 5, _ -> {} }` is refused by `hale check` (an arm that `return`s or `break`s on every path is fine beside the arms that give the value, even with unreachable statements after the `return`). In statement position a block's final expression is just evaluated, so `P -> { println("x") }` needs no `;`.
- **Typed bindings:** a name a pattern binds is a local of the arm with the type of what it binds: the matched value's type for a bare binding, the variant's declared value type for `Shape::Line(l)`, the element's type for a tuple part. It is checked wherever it is used, like any other local.
- **Flat patterns:** each part of a tuple pattern, like each value of a variant's pattern, is a binding, `_` or a literal (`(0, b) -> …`, `Shape::Line(l) -> …`). A nested pattern there (`((1, 2), 3)`, `(Light::Red, 3)`) is refused by `hale check`: bind the part and match the binding inside the arm.

### Naming a variant with a leading dot

The value being matched already says which enum an arm is about, so a pattern can name the variant alone with a leading dot: `.Result(n)` means `Outcome::Result(n)` when the value is an `Outcome`.

```hale
type Outcome = enum { Result(Int), Refused(String), Pending };

fn index_or(o: Outcome, fallback: Int) -> Int {
    return match o {
        .Result(n) -> n,
        .Refused(_) | .Pending -> fallback,
    };
}

fn refusal(o: Outcome) -> String {
    if let .Refused(why) = o { why } else { "" }
}
```

- It works in every pattern position: arms, alternatives, `if let`, `let … else` and a pattern `let`, and through an alias or a generic enum's instantiation. The two spellings can be mixed in one `match`, and exhaustiveness counts `.Pending` as `Outcome::Pending`.
- It is checked against the matched value's type. Against a value that is not an enum (an `Int`, a set, a generic body's type parameter), or with a name that is not one of the enum's variants, `hale check` refuses the pattern and suggests the nearest variant: "\`.Wrok(…)\`: enum \`Place\` has no variant \`Wrok\` — did you mean \`.Work\`?".
- A set's member is still matched by its type's name alone (`Book(b)`), not with a dot.
- It is a pattern only: a value is still built as `Outcome::Pending`.
- A variant's pattern names all of its values or none: `Outcome::Result` (or `.Result`) matches whatever the variant carries, while `.Result(a, b)` against `Result(Int)` is refused.

### Matching strings, and or-patterns

A `String` matches against string literals, and an arm may list several patterns separated by `|`; the arm runs when any one of them matches. This is the way to dispatch on a word: one decision, the subject named once, and a `_` arm that says what happens to everything else.

```hale
fn usage(verb: String) -> String {
    return match verb {
        "assign" | "unassign" -> verb + " <name> reviews <kind>:<node>",
        "close" -> "close <name>",
        _ -> "unknown verb",
    };
}
```

Alternatives work for every pattern form: literals (`1 | 2 | 3`), enum variants with or without payloads, set members, tuples. When the alternatives bind names, every alternative binds the same names at the same types, so the arm's body can use them whichever one matched:

```hale
type CtlError = enum { Invalid(String), NotFound(String), Conflict(String), NotReady(Int) };

fn problem(e: CtlError) -> String {
    return match e {
        CtlError::Invalid(p) | CtlError::NotFound(p) | CtlError::Conflict(p) -> p,
        CtlError::NotReady(h) -> f"not ready after {h} checks",
    };
}
```

- **Exhaustiveness** counts each alternative, so `Color::Red | Color::Green -> …, Color::Blue -> …` covers a three-color enum without `_`.
- **A guard** after the alternatives (`(x, _) | (_, x) if x > 0 -> x`) covers the whole arm. Alternatives are tried left to right, and when the guard is false for one alternative's bindings, the next alternative is tried.
- **Top level only:** `|` separates a whole arm's patterns. `E::A(1 | 2)` is refused; write `E::A(1) | E::A(2)`.
- An alternative an earlier arm or alternative already covers is never tried, and `hale check` warns about it.
- A whole arm an earlier unguarded arm already covers (the same string twice, the same variant twice, anything after `_`) never runs, and `hale check` refuses it, naming the arm that wins.
- Inside a guard or an arm's body, `|` is still the bitwise-or operator.

A ladder of `if verb == "assign" { … } else if verb == "close" { … }` tests is the same decision spelled longer. `hale check --warn-string-match` (or `hale verify --warn-string-match`) points out three or more such tests in a row on one string and suggests the `match`.

### Condition `match` (Scrutinee-less `match`)

Omit the value after `match` to test a sequence of boolean conditions top-to-bottom, using `else` as the catch-all arm:

```hale,fragment
let size = match {
    n < 10  -> "small",
    n < 100 -> "medium",
    else    -> "large",
};
```

Scrutinee-less `match` is shorthand for `match true { _ if n < 10 -> ..., _ -> ... }` and is ideal when routing or classifying across multiple predicates that return the same type:

```hale,fragment
return match {
    std::http::is_route(ctx, "GET", "/users")     -> self.list(),
    std::http::is_route(ctx, "GET", "/users/:id") -> self.show(id),
    else                                          -> not_found(),
};
```

### `if let` and `let … else`

When one pattern is the whole question, `if let` tests it without writing the `_` arm. It is the two-arm `match` `match e { P -> { … }, _ -> { … } }`, and like `if` it is an expression when it has an `else`:

```hale
type Side = enum { Buy, Sell, Other(String) };

fn label(side: Side) -> String {
    if let Side::Other(raw) = side { "other: " + raw } else { "known" }
}

fn note(side: Side) {
    if let Side::Other(raw) = side {
        println("unrecognized side ", raw);
    }
}
```

The pattern is any arm's pattern, alternatives included (`if let E::A(p) | E::B(p) = e { … }`), and its names exist only inside the first block. Links chain with plain ones: `if let … { } else if let … { } else if n > 0 { } else { }`.

`let … else` is the other way round: bind the pattern's names for the rest of the block, or leave. The `else` block runs when the pattern does not match, and it must leave, with `return`, `fail`, `break` or `continue` (or `terminate` / `violate` in a locus):

```hale
type Outcome = enum { Result(Int), Refused(String) };

fn doubled(o: Outcome) -> Int {
    let Outcome::Result(index) = o else {
        return -1;
    };
    return index * 2;
}
```

- An `else` that can finish is refused, and `hale check` names the path that does. A call finishes as far as this rule goes, even `std::process::exit(1)`: write `return` after it.
- A plain `let` takes a pattern that always matches, such as a tuple of names or a one-variant enum (`let Meters::M(n) = m;`). One that can fail to match is refused with "add `else { … }`".
- This is the enum counterpart of `or { return …; }` for a fallible call; Hale has no `Option` type to unwrap.

## Block Values and Statement Rules

A `{ ... }` block evaluates to its final expression when that expression omits the trailing semicolon `;`:

```hale,fragment
let label = {
    let base = compute();
    base + 1               // no semicolon: block evaluates to `base + 1`
};
```

A block whose final item ends with `;` has no value (`()`) and cannot be used where a value is expected.

A block whose last item is a `match` (no `;` after its closing brace) takes the match's value where the block is used as one — a `let`'s block, an arm of a `match` or `if` expression, the body of a function that returns a value ([Functions](./functions.md#function-declarations-and-return-values)) — so an arm can bind a local and then match on it. A trailing `match` whose every arm `return`s makes the block a diverging one: fine as a match arm, as an `if` arm beside one that yields the value, or as an `or { … }` substitute, but where the block alone must supply a value (a `let`'s block, a call argument, a condition, an operand of `&&`), `hale check` refuses it, as it refuses `let x = { return 1; };`:

```hale,fragment
let label = match kind {
    Kind::A -> {
        let m = n + 1;
        match m { 1 -> "one", _ -> "many" }
    },
    Kind::B -> "b",
};
```

Conversely, a standalone statement terminated by `;` must perform an action—such as a function or method call (whose return value, if any, is discarded), a locus instantiation, or an `or` clause on a fallible call. Writing a pure value expression as a statement (`total + 1;` or `p.name;`) fails compilation with `this expression's value is unused`.

Next: [Records, Enums & Set Types](../everyday/records.md).
