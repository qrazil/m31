#!/usr/bin/env python3
"""main.m31's route report, written again in CPython.

    python3 -I oracle.py < main.in | diff - main.out

Same formulas, same order of operations, CPython's `math` (the platform
libm). `math.sin` and friends here and in lib/math.m31 are each within an
ulp or two of the true value, not bit-identical, so a printed digit could in
principle differ where a value sits right on a rounding boundary. Every
number this script prints is therefore checked to lie at least 1e-6 of its
last printed place away from such a boundary -- many orders of magnitude
more than a few ulps of error can move it -- and the script fails rather
than print a line the two programs could disagree on.

`format(x, '.Nf')` is `x.to_fixed(N)`, `format(x, ',.Nf')` is
`text.group_digits(x.to_fixed(N))`, and the stop names are checked to be one
cell per code point, so `ljust`/`rjust` are `unicode.pad`.
"""
import math
import sys
import unicodedata

EARTH_RADIUS_KM = 6371.0088
KM_PER_MILE = 1.609344
MARGIN = 1e-6


def fixed(x, places, group=False):
    scaled = abs(x) * 10.0**places
    frac = scaled - math.floor(scaled)
    assert abs(frac - 0.5) > MARGIN, (x, places)
    return format(x, (",." if group else ".") + "%df" % places)


def cells(s):
    for c in s:
        assert unicodedata.east_asian_width(c) not in ("W", "F"), c
        assert unicodedata.category(c)[0] not in ("M", "C"), c
    return len(s)


def distance_km(a, b):
    phi1 = math.radians(a[1])
    phi2 = math.radians(b[1])
    half_dphi = math.radians(b[1] - a[1]) / 2.0
    half_dlambda = math.radians(b[2] - a[2]) / 2.0
    sin_dphi = math.sin(half_dphi)
    sin_dlambda = math.sin(half_dlambda)
    chord = sin_dphi * sin_dphi + math.cos(phi1) * math.cos(phi2) * sin_dlambda * sin_dlambda
    return 2.0 * EARTH_RADIUS_KM * math.asin(math.sqrt(min(chord, 1.0)))


def bearing_degrees(a, b):
    phi1 = math.radians(a[1])
    phi2 = math.radians(b[1])
    dlambda = math.radians(b[2] - a[2])
    east = math.sin(dlambda) * math.cos(phi2)
    north = math.cos(phi1) * math.sin(phi2) - math.sin(phi1) * math.cos(phi2) * math.cos(dlambda)
    return math.fmod(math.degrees(math.atan2(east, north)) + 360.0, 360.0)


def format_km(x):
    return fixed(x, 3, group=True) + " km"


def main():
    stops = []
    for raw in sys.stdin.buffer.read().decode("utf-8").split("\n"):
        line = raw[:-1] if raw.endswith("\r") else raw
        fields = line.split("\t")
        if not line.startswith("#") and len(fields) == 3:
            stops.append((fields[0], float(fields[1]), float(fields[2])))
    out = []
    width = max(cells(s[0]) for s in stops)
    legs = []
    total = 0.0
    for a, b in zip(stops, stops[1:]):
        leg = distance_km(a, b)
        legs.append(leg)
        total = total + leg
        route = a[0].ljust(width) + " -> " + b[0].ljust(width)
        bearing = fixed(bearing_degrees(a, b), 1) if leg > 0.0 else "-"
        out.append(route + format_km(leg).rjust(16) + "  bearing " + bearing.rjust(5))
    count = float(len(legs))
    mean = total / count
    squares = 0.0
    for leg in legs:
        squares = squares + (leg - mean) * (leg - mean)
    stddev = math.sqrt(squares / count)
    out.append("legs:     %d" % len(legs))
    out.append("total:    " + format_km(total) + " (" + fixed(total / KM_PER_MILE, 1, group=True) + " mi)")
    out.append("mean:     " + format_km(mean))
    out.append("stddev:   " + format_km(stddev))
    out.append("shortest: " + format_km(min(legs)))
    out.append("longest:  " + format_km(max(legs)))
    sum_x = sum_y = sum_z = 0.0
    for _, lat, lon in stops:
        phi = math.radians(lat)
        lam = math.radians(lon)
        sum_x = sum_x + math.cos(phi) * math.cos(lam)
        sum_y = sum_y + math.cos(phi) * math.sin(lam)
        sum_z = sum_z + math.sin(phi)
    centre_lat = math.degrees(math.atan2(sum_z, math.hypot(sum_x, sum_y)))
    centre_lon = math.degrees(math.atan2(sum_y, sum_x))
    out.append("centroid: " + fixed(centre_lat, 3) + ", " + fixed(centre_lon, 3))
    sys.stdout.write("\n".join(out) + "\n")


main()
