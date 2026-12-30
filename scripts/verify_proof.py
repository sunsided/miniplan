#!/usr/bin/env python3
"""Verify a proof that `miniplan solve --proof` wrote.

VeriPB checks that the formula is contradictory. That only proves the bound if the formula is
about an invariant, so this script first checks what VeriPB cannot know: the invariant is
defined by the state and the cost alone, and in the same way before and after a step.
It trusts the rest of the first section, which describes the task.

    python3 scripts/verify_proof.py proof.opb proof.pbp [--veripb PATH]
"""

import argparse
import re
import subprocess
import sys

SECTIONS = ["task", "invariant before", "invariant after", "claim"]
CLAIMS = {"init", "goal", "step"}
STATE_VARIABLE = re.compile(r"[xc]\d+")
VARIABLE = re.compile(r"(?<![@\w^])[a-z]\w*\^?")


class Rejected(Exception):
    """The formula does not have the required form."""


def require(condition, message):
    """Raise `Rejected` with `message` unless `condition` holds."""
    if not condition:
        raise Rejected(message)


def split_sections(lines):
    """The constraints of each section, by section title."""
    sections, title = {}, None
    for line in lines:
        if line.startswith("* section: "):
            title = line.removeprefix("* section: ")
            require(title not in sections, f"section `{title}` appears twice")
            sections[title] = []
        elif not line.startswith("*"):
            require(title is not None, f"constraint outside a section: {line}")
            sections[title].append(line)
    require(list(sections) == SECTIONS, f"unexpected sections: {list(sections)}")
    return sections


def without_labels(line):
    """`line` without its leading constraint labels."""
    return re.sub(r"^(@\S+ )+", "", line)


def parse(line):
    """The `(coefficient, literal)` pairs and the degree of the constraint `line`."""
    *terms, relation, degree, end = without_labels(line).split()
    require((relation, end) == (">=", ";"), f"not a constraint: {line[:80]}")
    pairs = [(int(number), literal) for number, literal in zip(terms[::2], terms[1::2])]
    require(all(number >= 0 for number, _ in pairs), f"negative number: {line[:80]}")
    return pairs, int(degree)


def negated(literal):
    """The literal that is true if and only if `literal` is false."""
    return literal[1:] if literal.startswith("~") else "~" + literal


def parse_definition(only_if, if_):
    """The variable and the variables in the body of the definition with these two lines.

    `v` if and only if `body >= degree` takes the lines `degree ~v + body >= degree` and
    `rest v + negated body >= rest`, where `rest` is what the body can miss at most, plus 1.
    """
    (escape, *body), degree = parse(only_if)
    variable = negated(escape[1])
    rest = sum(number for number, _ in body) + 1 - degree
    converse = [(rest, variable)] + [(number, negated(literal)) for number, literal in body]
    require(
        escape[0] == degree and parse(if_) == (converse, rest),
        f"not a definition: {only_if[:80]}",
    )
    return variable, [literal.lstrip("~") for _, literal in body]


def check_definitions(lines, reserved):
    """Check that each pair of lines defines a new variable by the state, the cost or earlier ones."""
    defined = set()
    require(len(lines) % 2 == 0, "a definition is incomplete")
    for only_if, if_ in zip(lines[::2], lines[1::2]):
        variable, body = parse_definition(only_if, if_)
        require(VARIABLE.fullmatch(variable), f"not a variable: {variable}")
        require(
            variable not in reserved | defined and not STATE_VARIABLE.fullmatch(variable),
            f"`{variable}` is not new",
        )
        for used in body:
            require(
                used in defined or STATE_VARIABLE.fullmatch(used),
                f"`{variable}` depends on `{used}`",
            )
        defined.add(variable)
    require("inv" in defined, "the invariant has no definition")


def check_claim(lines):
    """Check that the claim is about the initial state, the goal and one step."""
    init, goal, *rest = map(without_labels, lines)
    for name, line, literal in [("init", init, "~inv"), ("goal", goal, "inv")]:
        terms, degree = parse(line)
        weights = [degree] + [1] * degree
        require([number for number, _ in terms] == weights, f"wrong claim `{name}`")
        ends = (terms[0][1], terms[-1][1])
        require(ends == (f"~{name}", literal), f"wrong claim `{name}`")
    require(len(rest) == 3, "wrong number of claims")
    require(rest[0] == "2 ~step 1 inv 1 ~inv^ >= 2 ;", "wrong claim for the steps")
    require(re.fullmatch(r"1 ~step (1 t\d+ )*>= 1 ;", rest[1]), "wrong claim for the steps")
    require(rest[2] == "1 init 1 goal 1 step >= 1 ;", "wrong combination of the claims")


def check_bound(lines, bound):
    """Check that the first two constraints limit the cost before and after to below `bound`."""
    digits = max(bound - 1, 0).bit_length()
    degree = 2**digits - bound
    for line, time in zip(lines, ["", "^"]):
        terms = "".join(f"{2**digit} ~c{digit}{time} " for digit in range(digits))
        require(without_labels(line) == f"{terms}>= {degree} ;", f"the bound is not {bound}")


def check_formula(lines):
    """Check the form of the formula in `lines`. Returns the bound it claims."""
    title = re.fullmatch(r"\* Every plan costs at least (\d+)\.", lines[0])
    require(title, "the formula names no bound")
    bound = int(title[1])
    sections = split_sections(lines)
    check_bound(sections["task"][:2], bound)
    before, after = sections["invariant before"], sections["invariant after"]
    renamed = [
        VARIABLE.sub(lambda match: match[0] + "^", without_labels(line))
        for line in before
    ]
    reserved = CLAIMS | set(VARIABLE.findall(" ".join(sections["task"])))
    require(renamed == list(map(without_labels, after)), "the invariant changes with the step")
    check_definitions(before, reserved)
    check_claim(sections["claim"])
    return bound


def main():
    """Run the checks and exit with 1 if one fails."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("formula", help="the .opb file")
    parser.add_argument("derivation", help="the .pbp file")
    parser.add_argument("--veripb", default="veripb", help="the VeriPB binary")
    args = parser.parse_args()

    with open(args.formula, encoding="utf-8") as file:
        lines = file.read().splitlines()
    try:
        bound = check_formula(lines)
    except Rejected as error:
        sys.exit(f"rejected: {error}")

    command = [args.veripb, args.formula, args.derivation]
    done = subprocess.run(command, capture_output=True, text=True, check=False)
    if done.returncode != 0 or "s VERIFIED UNSATISFIABLE" not in done.stdout:
        sys.exit(f"rejected by VeriPB:\n{done.stdout}{done.stderr}")
    print(f"Verified: every plan costs at least {bound}.")


if __name__ == "__main__":
    main()
