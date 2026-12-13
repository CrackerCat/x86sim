"""Compares two simhidcmp outputs (tests/simhid/simhidcmp.m): Apple's SimulatorHID's and x86Sim's own, case by case.
    python3 tests/simhid/compare.py <apple output> <ours output>
A case is the lines after its "== <name>" line. They must be the same, except:
  - Apple's PhysicalDeviceUniqueID of the Apple TV remote is a new UUID at each start (so is ours): any UUID matches;
  - where Apple's hit an assertion (an event for a target it has no service for, a disconnected service), Apple's
    raises an exception that ends backboardd; ours logs and drops the event: such a case must have no event in ours.
Prints the differences; exit status 1 if there are any."""
import re, sys

UUID = re.compile(r'"[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}"')


def cases(path):
    out, name = {"(start)": []}, "(start)"
    order = [name]
    with open(path, errors="replace") as f:
        for line in f:
            line = line.rstrip("\n")
            if line.startswith("== "):
                name = line[3:]
                if name in out:   # the same case name again (create-digitizers): keep them apart
                    name += "#%d" % len(order)
                out[name] = []
                order.append(name)
                continue
            # only the recorded lines (an NSArray dump of an assertion continues on indented lines)
            if re.match(r"^(add|remove|terminate|event|client|assert|gskb|registered|notify-register) ", line):
                out[name].append(UUID.sub('"<uuid>"', line))
    return order, out


def compare(apple_path, ours_path):
    order, apple = cases(apple_path)
    _, ours = cases(ours_path)
    bad = []
    for name in order:
        a, o = apple[name], ours.get(name)
        if o is None:
            bad.append("%s: missing in ours" % name)
            continue
        if any(l.startswith("assert ") for l in a):
            # Apple's ends backboardd here: ours drops the event (and logs it)
            if any(l.startswith(("event ", "client ")) for l in o):
                bad.append("%s: Apple's asserts (%s), ours sent: %s" % (name, a[0][7:80], o))
            continue
        if a != o:
            bad.append("%s:\n  apple: %s\n  ours:  %s" % (name, "\n         ".join(a) or "(nothing)", "\n         ".join(o) or "(nothing)"))
    for name in ours:
        if name not in apple:
            bad.append("%s: only in ours" % name)
    return order, bad


if __name__ == "__main__":
    order, bad = compare(sys.argv[1], sys.argv[2])
    for b in bad:
        print(b)
    print("%d cases, %d differ" % (len(order), len(bad)))
    sys.exit(1 if bad else 0)
