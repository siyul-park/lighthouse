import os.path
import numpy as np
import pytest
from pytest import mark as marks


def local() -> None:
    pass


@marks.parametrize("n", [1])
def run(x, n):
    local()
    np.array(x)
    os.path.join(x)
    pytest.fail("x")
    print(x)
    x.go()
    g = len
    g(x)
