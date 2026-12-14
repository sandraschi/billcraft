"""Validate ebInterface 6.1 files against the official AUSTRIAPRO schema.

Usage:
  git clone --depth 1 https://github.com/austriapro/ebinterface-standards
  cargo test -p billcraft-store ebinterface_samples_for_schema_check
  python scripts/validate-ebinterface.py <path-to>/ebinterface-standards/schemas/ebInterface6p1/Invoice.xsd <dir-or-files...>

The test writes its samples to <temp>/billcraft-ebinterface-samples.
Needs Python 3 and lxml (pip install lxml). Exit code 1 when a file fails.
"""

import pathlib
import sys

from lxml import etree


def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__)
        return 2
    schema = etree.XMLSchema(etree.parse(sys.argv[1]))
    files = []
    for arg in sys.argv[2:]:
        p = pathlib.Path(arg)
        files.extend(sorted(p.glob("*.xml")) if p.is_dir() else [p])
    failed = 0
    for f in files:
        doc = etree.parse(str(f))
        if schema.validate(doc):
            print(f"valid    {f.name}")
        else:
            failed += 1
            print(f"INVALID  {f.name}")
            for err in schema.error_log:
                print(f"         line {err.line}: {err.message}")
    print(f"{len(files) - failed} of {len(files)} valid")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
