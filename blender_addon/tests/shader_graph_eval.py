"""Test helper: the value of a shader graph at one point, with no Blender.

``evaluate`` follows ``docs/shader-graph-contract.md``: each operation gives
the result of its Blender node. The tests compare it with the nodes that the
add-on makes (``fake_nodes.py`` in the stub suite, Cycles in
``test_translated_blender.py``).

``values``: graph input name -> a float or three floats (not for textures).
``sample(texture name, (u, v, w))`` gives ``((r, g, b), alpha)`` as the
shader's sampler returns it: the coordinate is the game's (V down), the
colour is after the decode of the encoding.
"""

from __future__ import annotations

import math
from typing import Any, Callable

Vector = tuple[float, float, float]


def vec(value: Any) -> Vector:
    return tuple(value) if isinstance(value, (tuple, list)) else (value, value, value)


def _div(a: float, b: float) -> float:
    return a / b if b != 0.0 else 0.0


def _pow(a: float, b: float) -> float:
    if a >= 0.0:
        return a**b
    return a**b if float(b).is_integer() else 0.0


def _frem(a: float, b: float) -> float:
    """The sign of the result is the sign of ``a`` (truncated, as C ``fmod``)."""
    return math.fmod(a, b) if b != 0.0 else 0.0


def _log(a: float, base: float) -> float:
    if a <= 0.0 or base <= 0.0:
        return 0.0
    return _div(math.log(a), math.log(base))


def _smoothstep(edge0: float, edge1: float, x: float) -> float:
    t = min(max(_div(x - edge0, edge1 - edge0), 0.0), 1.0)
    return t * t * (3.0 - 2.0 * t)


FLOAT_OPS: dict[str, Callable[..., float]] = {
    "add": lambda a, b: a + b,
    "sub": lambda a, b: a - b,
    "mul": lambda a, b: a * b,
    "div": _div,
    "min": min,
    "max": max,
    "pow": _pow,
    "lt": lambda a, b: float(a < b),
    "gt": lambda a, b: float(a > b),
    "sqrt": lambda a: math.sqrt(a) if a > 0.0 else 0.0,
    "abs": abs,
    "floor": lambda a: float(math.floor(a)),
    "fract": lambda a: a - math.floor(a),
    "sin": math.sin,
    "cos": math.cos,
    "sign": lambda a: float((a > 0.0) - (a < 0.0)),
    "frem": _frem,
    "exp": math.exp,
    "log": _log,
    # Cycles svm_math NODE_MATH_COMPARE: FLT_EPSILON = 2^-23.
    "compare": lambda a, b, epsilon: float(a == b or abs(a - b) <= max(epsilon, 2.0 ** -23)),
    "madd": lambda a, b, c: a * b + c,
    "clamp": lambda x, low, high: min(max(x, low), high),
    "mix": lambda a, b, t: a * (1.0 - t) + b * t,
    "smoothstep": _smoothstep,
}
#: Vector operation -> the float operation that it does for each component.
COMPONENT_OPS = {
    "vadd": "add", "vsub": "sub", "vmul": "mul", "vdiv": "div", "vmin": "min", "vmax": "max",
    "vabs": "abs", "vfloor": "floor", "vfract": "fract", "vmadd": "madd", "vmix": "mix",
}


def apply(op: str, args: list[Any]) -> Any:
    """The result of one operation that is not ``sample`` or ``call``."""
    if op in FLOAT_OPS:
        return FLOAT_OPS[op](*args)
    if op in COMPONENT_OPS:
        vectors = [vec(arg) for arg in args]
        return tuple(FLOAT_OPS[COMPONENT_OPS[op]](*(v[i] for v in vectors)) for i in range(3))
    if op == "scale":
        return tuple(c * args[1] for c in vec(args[0]))
    if op == "dot":
        return sum(a * b for a, b in zip(vec(args[0]), vec(args[1])))
    if op == "normalize":
        v = vec(args[0])
        length = math.sqrt(sum(c * c for c in v))
        return tuple(_div(c, length) for c in v)
    if op == "combine":
        return tuple(args)
    if op == "separate":
        return dict(zip("xyz", vec(args[0])))
    raise KeyError(op)


def evaluate(graph: Any, values: dict[str, Any], sample: Callable[[str, Vector], tuple[Vector, float]]) -> dict[str, Any]:
    regions = {region.name: region for region in graph.regions}

    def run(ops: Any, sockets: dict[str, Any]) -> Callable[[Any], Any]:
        results: dict[str, Any] = {}

        def value(ref: Any) -> Any:
            if ref.kind in ("float", "vector"):
                return ref.value
            if ref.kind == "input":
                return values[ref.value]
            if ref.kind == "socket":
                return sockets[ref.value]
            return results[ref.value][ref.output] if ref.output else results[ref.value]

        for op in ops:
            args = [value(arg) for arg in op.args]
            if op.op == "sample":
                color, alpha = sample(op.texture, vec(args[0]))
                results[op.id] = {"color": color, "alpha": alpha}
            elif op.op == "call":
                region = regions[op.region]
                inner = run(region.ops, {socket.name: arg for socket, arg in zip(region.inputs, args)})
                results[op.id] = {output.name: inner(output.value) for output in region.outputs}
            else:
                results[op.id] = apply(op.op, args)
        return value

    value = run(graph.ops, {})
    return {name: value(ref) for name, ref in graph.outputs.items()}
