"""Helpers of the tests: a project written to a temporary directory and indexed through the provider."""

import os
import tempfile
from typing import Any

from lang_python.project import Model, Project
from lang_python.provider import Provider


def write_project(root: str, files: dict[str, str]) -> None:
    for rel, text in files.items():
        path = os.path.join(root, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(text)


def host_tests(paths: list[str]) -> list[str]:
    """What the host takes for tests among the paths the fixtures use."""
    return [p for p in paths if p.rsplit("/", 1)[-1].startswith("test_") or "tests" in p.split("/")[:-1]]


def request(
    root: str, paths: list[str], regions: list[Any] | None = None, options: Any = None, tests: list[str] | None = None
) -> dict[str, Any]:
    units: list[Any] = [{"id": p, "key": "0", "files": [{"path": p, "hash": "0"}]} for p in paths]
    if regions:
        units.append({"id": "#regions", "key": "0", "regions": regions})
    context: dict[str, Any] = {"options": {} if options is None else {"python": options}}
    return {
        "project": {"root": root},
        "language": "python",
        "units": units,
        "files": paths,
        "tests": host_tests(paths) if tests is None else tests,
        "context": context,
    }


def whole(result: dict[str, Any]) -> dict[str, Any]:
    """The answers of all units as one: their fragments, sources, notices and gaps together."""
    answers = result["units"]
    return {
        "units": answers,
        "fragments": [f for answer in answers for f in answer["fragments"]],
        "notices": [*result["notices"], *(n for answer in answers for n in answer["notices"])],
        "incomplete": [*result["incomplete"], *(i for answer in answers for i in answer["incomplete"])],
    }


def index(
    files: dict[str, str],
    paths: list[str] | None = None,
    regions: list[Any] | None = None,
    options: Any = None,
    tests: list[str] | None = None,
):
    """Indexes a project of in-memory files; the requested paths default to all of them."""
    with tempfile.TemporaryDirectory() as root:
        write_project(root, files)
        wanted = sorted(files) if paths is None else paths
        asked = request(root, wanted, regions, options, tests)
        return whole(Provider("lang-python", "0").index(asked))  # type: ignore[arg-type]


def fragment(result: dict[str, Any], path: str) -> dict[str, Any]:
    return next(f for f in result["fragments"] if f["file"]["path"] == path)


def symbols(result: dict[str, Any], path: str) -> dict[str, dict[str, Any]]:
    return {s["id"]: s for s in fragment(result, path)["symbols"]}


def placed(fragment_: dict[str, Any]) -> list[dict[str, Any]]:
    """The references of a fragment one by one, each with the holder its group states."""
    return [
        {**reference, "from": holder["from"]}
        for holder in fragment_["references"]
        for reference in holder["references"]
    ]


def references(result: dict[str, Any], path: str, kind: str | None = None) -> list[tuple[str, str, str, str]]:
    found = []
    for e in placed(fragment(result, path)):
        if kind is not None and e["kind"] != kind:
            continue
        source = e["from"].get("symbol") or e["from"]["module"]
        found.append((e["kind"], source, e["to"], e["resolution"]))
    return found


def model_of(files: dict[str, str]) -> Model:
    """The model of a project of in-memory files: nothing is read from the disk."""
    with tempfile.TemporaryDirectory() as root:
        return Model(Project(root, files, tests=host_tests(list(files))))
