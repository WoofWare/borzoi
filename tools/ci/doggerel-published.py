"""Checks that nuget.org has the package that we built.

Usage: python3 -I doggerel-published.py PACKAGE OUTPUT

PACKAGE is the package that we built, `<directory>/WoofWare.Doggerel.<version>.nupkg`. This waits
until nuget.org has that version, downloads it to OUTPUT, and fails unless the contents are the
same as PACKAGE's.
"""

import http.client
import sys
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

NAME = "WoofWare.Doggerel"
# nuget.org checks a new package before making it available. That usually takes a few minutes.
TIMEOUT_SECONDS = 75 * 60
# nuget.org adds this file to every package.
SIGNATURE = ".signature.p7s"


def download(name: str, version: str, timeout: float) -> bytes:
    """Downloads a version of a package, once nuget.org has it."""
    name = name.lower()
    url = f"https://api.nuget.org/v3-flatcontainer/{name}/{version}/{name}.{version}.nupkg"
    deadline = time.monotonic() + timeout
    while True:
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                return response.read()
        except (
            urllib.error.URLError,
            http.client.HTTPException,
            TimeoutError,
            ConnectionError,
        ) as error:
            if time.monotonic() >= deadline:
                sys.exit(f"error: could not download {url}: {error}")
            print(f"{url} is not available yet: {error}", flush=True)
            time.sleep(20)


def contents(package: Path) -> dict[str, bytes]:
    """The files in a package, except for nuget.org's signature."""
    with zipfile.ZipFile(package) as archive:
        names = archive.namelist()
        if len(set(names)) != len(names):
            sys.exit(f"error: {package} contains two files with the same name")
        return {name: archive.read(name) for name in names if name != SIGNATURE}


def main(name: str, ours: Path, output: Path, timeout: float) -> None:
    prefix, suffix = f"{name}.", ".nupkg"
    if not (ours.name.startswith(prefix) and ours.name.endswith(suffix)):
        sys.exit(f"error: {ours} is not a package called {name}")
    version = ours.name[len(prefix) : -len(suffix)]
    output.write_bytes(download(name, version, timeout))
    built, published = contents(ours), contents(output)
    different = sorted(
        file for file in built.keys() | published.keys() if built.get(file) != published.get(file)
    )
    if different:
        sys.exit(f"error: nuget.org's {name} {version} differs from ours in: {', '.join(different)}")
    print(f"nuget.org has {name} {version}, and its contents are the same as ours")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(NAME, Path(sys.argv[1]), Path(sys.argv[2]), TIMEOUT_SECONDS)
