#!/usr/bin/env python3
"""A logosctl whose module is a file: {"answers": {method: [answer, ...]}, "calls": []}.

The last answer of a method repeats. An answer of "silence" ends without one.
"""

import json
import os
import sys

arguments = sys.argv[1:]
position = arguments.index("call")
_, module, method, *rest = arguments[position:]
path = os.environ["FAKE_LOGOSCTL"]
with open(path, encoding="utf-8") as file:
    state = json.load(file)
request = json.loads(rest[0].removeprefix("json:")) if rest else None
state["calls"].append([method, request])
answers = state["answers"].get(method, [{"status": "error", "error": "not_expected"}])
answer = answers.pop(0) if len(answers) > 1 else answers[0]
with open(path, "w", encoding="utf-8") as file:
    json.dump(state, file)
if module != "liquidation_module" or answer == "silence":
    print("timed out", file=sys.stderr)
    sys.exit(1)
print("a line of a log")
print(json.dumps({"status": "ok", "result": answer}))
