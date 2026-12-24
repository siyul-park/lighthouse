"""The Python fences of host files: each is a module of its own, answered in the fence's own coordinates."""

import posixpath
from dataclasses import dataclass

from lang_python.sdk.wire import FileRef


@dataclass
class RegionUnit:
    """One fence as a unit of its own: a file beside its host that uses the project from outside."""

    path: str
    """The path the host gave the region; the answer names the fence by it."""
    label: str
    """Where the fence is, as a person reads it."""
    rel: str
    text: str


def plan_regions(files: list[FileRef]) -> list[RegionUnit]:
    """The units of the fences among the files of a request, in their order."""
    units: list[RegionUnit] = []
    for file in files:
        region = file.get("region")
        if region is not None:
            rel = posixpath.join(file["path"], "snippet.py")
            units.append(RegionUnit(file["path"], region["label"], rel, region["text"]))
    return units
