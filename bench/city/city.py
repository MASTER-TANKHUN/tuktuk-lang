# The same program as city.tuk, step by step.
import sys
import time

sys.setrecursionlimit(10_000)
START = time.perf_counter()


def clock():
    return time.perf_counter() - START


def random(seed, limit):
    seed[0] = (seed[0] * 1103515245 + 12345) % 2147483648
    return seed[0] // 8 % limit


# ---- 1. shortest paths


def heap_push(heap, size, value):
    i = size[0]
    size[0] += 1
    while i > 0:
        parent = (i - 1) // 2
        if heap[parent] <= value:
            break
        heap[i] = heap[parent]
        i = parent
    heap[i] = value


def heap_pop(heap, size):
    top = heap[0]
    size[0] -= 1
    n = size[0]
    value = heap[n]
    i = 0
    while True:
        child = 2 * i + 1
        if child >= n:
            break
        if child + 1 < n and heap[child + 1] < heap[child]:
            child += 1
        if heap[child] >= value:
            break
        heap[i] = heap[child]
        i = child
    heap[i] = value
    return top


def add_road(first, next, to, cost, a, b, c):
    to.append(b)
    cost.append(c)
    next.append(first[a])
    first[a] = len(to) - 1


def dijkstra(n, first, next, to, cost, start, heap):
    far = 1_000_000_000_000
    dist = [far] * n
    size = [0]
    dist[start] = 0
    heap_push(heap, size, start)
    while size[0] > 0:
        key = heap_pop(heap, size)
        u = key % n
        d = key // n
        if d > dist[u]:
            continue
        e = first[u]
        while e >= 0:
            v = to[e]
            through = d + cost[e]
            if through < dist[v]:
                dist[v] = through
                heap_push(heap, size, through * n + v)
            e = next[e]
    return dist


# ---- 2. best tour


def best_tour(k, d):
    far = 1_000_000_000_000
    bit = [1] * (k + 1)
    for i in range(k):
        bit[i + 1] = bit[i] * 2
    sets = bit[k]
    has = [False] * (sets * k)
    for set in range(sets):
        for j in range(k):
            has[set * k + j] = set // bit[j] % 2 == 1
    best = [far] * (sets * k)
    best[k] = 0
    for set in range(1, sets):
        for last in range(k):
            so_far = best[set * k + last]
            if so_far == far:
                continue
            for stop in range(k):
                if has[set * k + stop]:
                    continue
                at = (set + bit[stop]) * k + stop
                total = so_far + d[last * k + stop]
                if total < best[at]:
                    best[at] = total
    answer = far
    for last in range(1, k):
        answer = min(answer, best[(sets - 1) * k + last] + d[last * k])
    return answer


# ---- 3. max flow


def add_pipe(first, next, to, room, a, b, c):
    add_road(first, next, to, room, a, b, c)
    add_road(first, next, to, room, b, a, 0)


def find_levels(first, next, to, room, level, queue, s, t):
    for i in range(len(level)):
        level[i] = -1
    level[s] = 0
    queue[0] = s
    read = 0
    write = 1
    while read < write:
        u = queue[read]
        read += 1
        e = first[u]
        while e >= 0:
            v = to[e]
            if room[e] > 0 and level[v] < 0:
                level[v] = level[u] + 1
                queue[write] = v
                write += 1
            e = next[e]
    return level[t] >= 0


def send(u, t, amount, now, next, to, room, level):
    if u == t:
        return amount
    while now[u] >= 0:
        e = now[u]
        v = to[e]
        if room[e] > 0 and level[v] == level[u] + 1:
            sent = send(v, t, min(amount, room[e]), now, next, to, room, level)
            if sent > 0:
                room[e] -= sent
                if e % 2 == 0:
                    room[e + 1] += sent
                else:
                    room[e - 1] += sent
                return sent
        now[u] = next[e]
    return 0


def max_flow(n, first, next, to, room, s, t):
    level = [0] * n
    queue = [0] * n
    now = [0] * n
    total = 0
    while find_levels(first, next, to, room, level, queue, s, t):
        for i in range(n):
            now[i] = first[i]
        while True:
            sent = send(s, t, 1_000_000_000, now, next, to, room, level)
            if sent == 0:
                break
            total += sent
    return total


# ---- 4. traffic jams


def jam_add(top, added, node, l, r, start, end, amount):
    if end <= l or r <= start:
        return
    if start <= l and r <= end:
        top[node] += amount
        added[node] += amount
        return
    middle = (l + r) // 2
    jam_add(top, added, 2 * node, l, middle, start, end, amount)
    jam_add(top, added, 2 * node + 1, middle, r, start, end, amount)
    top[node] = max(top[2 * node], top[2 * node + 1]) + added[node]


def jam_max(top, added, node, l, r, start, end):
    if end <= l or r <= start:
        return 0
    if start <= l and r <= end:
        return top[node]
    middle = (l + r) // 2
    left = jam_max(top, added, 2 * node, l, middle, start, end)
    right = jam_max(top, added, 2 * node + 1, middle, r, start, end)
    return max(left, right) + added[node]


# ---- 5. longest repeat


def suffix_array(s, letters):
    n = len(s)
    sorted = [0] * n
    count = [0] * (max(letters, n) + 1)
    rank = [0] * n
    second = [0] * n
    kinds = letters
    for i in range(n):
        rank[i] = s[i]
        count[s[i]] += 1
    for i in range(1, kinds):
        count[i] += count[i - 1]
    for i in range(n - 1, -1, -1):
        count[rank[i]] -= 1
        sorted[count[rank[i]]] = i
    width = 1
    while width < n:
        p = 0
        for i in range(n - width, n):
            second[p] = i
            p += 1
        for i in range(n):
            if sorted[i] >= width:
                second[p] = sorted[i] - width
                p += 1
        for i in range(kinds):
            count[i] = 0
        for i in range(n):
            count[rank[i]] += 1
        for i in range(1, kinds):
            count[i] += count[i - 1]
        for back in range(n - 1, -1, -1):
            i = second[back]
            count[rank[i]] -= 1
            sorted[count[rank[i]]] = i
        old = rank
        rank = second
        second = old
        rank[sorted[0]] = 0
        kinds = 1
        for i in range(1, n):
            a = sorted[i - 1]
            b = sorted[i]
            a_next = old[a + width] if a + width < n else -1
            b_next = old[b + width] if b + width < n else -1
            if old[a] != old[b] or a_next != b_next:
                kinds += 1
            rank[b] = kinds - 1
        if kinds == n:
            break
        width *= 2
    return sorted


def longest_repeat(s, sorted):
    n = len(s)
    rank = [0] * n
    for i in range(n):
        rank[sorted[i]] = i
    same = 0
    longest = 0
    for i in range(n):
        if rank[i] == 0:
            same = 0
            continue
        j = sorted[rank[i] - 1]
        while i + same < n and j + same < n and s[i + same] == s[j + same]:
            same += 1
        longest = max(longest, same)
        if same > 0:
            same -= 1
    return longest


# ---- 6. fares


def power(base, times):
    result = 1
    while times > 0:
        if times % 2 == 1:
            result = result * base % 998244353
        base = base * base % 998244353
        times //= 2
    return result


def transform(a, backwards):
    n = len(a)
    swap = [0] * n
    for i in range(1, n):
        swap[i] = swap[i // 2] // 2 + i % 2 * (n // 2)
        if i < swap[i]:
            a[i], a[swap[i]] = a[swap[i]], a[i]
    size = 2
    while size <= n:
        root = power(3, 998244352 // size)
        if backwards:
            root = power(root, 998244351)
        half = size // 2
        for start in range(0, n, size):
            w = 1
            for j in range(start, start + half):
                u = a[j]
                v = a[j + half] * w % 998244353
                sum = u + v
                if sum >= 998244353:
                    sum -= 998244353
                difference = u - v
                if difference < 0:
                    difference += 998244353
                a[j] = sum
                a[j + half] = difference
                w = w * root % 998244353
        size *= 2
    if backwards:
        scale = power(n, 998244351)
        for i in range(n):
            a[i] = a[i] * scale % 998244353


# ---- 7. prices


def solve(n, m, b):
    for column in range(n):
        pivot = column
        for row in range(column + 1, n):
            if abs(m[row * n + column]) > abs(m[pivot * n + column]):
                pivot = row
        for j in range(n):
            m[column * n + j], m[pivot * n + j] = m[pivot * n + j], m[column * n + j]
        b[column], b[pivot] = b[pivot], b[column]
        for row in range(column + 1, n):
            f = m[row * n + column] / m[column * n + column]
            for j in range(column, n):
                m[row * n + j] -= f * m[column * n + j]
            b[row] -= f * b[column]
    for row in range(n - 1, -1, -1):
        sum = b[row]
        for j in range(row + 1, n):
            sum -= m[row * n + j] * b[j]
        b[row] = sum / m[row * n + row]


# ---- the whole city


def main():
    seed = [20261215]
    t = clock()
    crossings = 20_000
    roads = 60_000
    first = [-1] * crossings
    next, to, cost = [], [], []
    for i in range(1, crossings + roads):
        a = i - 1
        b = i
        if i >= crossings:
            a = random(seed, crossings)
            b = random(seed, crossings)
        c = 1 + random(seed, 1000)
        add_road(first, next, to, cost, a, b, c)
        add_road(first, next, to, cost, b, a, c)
    k = 16
    stops = [random(seed, crossings) for _ in range(k)]
    heap = [0] * (len(to) + 1)
    between = [0] * (k * k)
    all = 0
    for i in range(k):
        dist = dijkstra(crossings, first, next, to, cost, stops[i], heap)
        for j in range(k):
            between[i * k + j] = dist[stops[j]]
        for x in dist:
            all = (all * 31 + x) % 1_000_000_007
    print("1 shortest paths", all)
    print("time 1", clock() - t)

    t = clock()
    print("2 best tour", best_tour(k, between))
    print("time 2", clock() - t)

    t = clock()
    layers = 60
    width = 60
    nodes = layers * width + 2
    pipe_first = [-1] * nodes
    pipe_next, pipe_to, room = [], [], []
    for i in range(width):
        add_pipe(pipe_first, pipe_next, pipe_to, room, nodes - 2, i, 1_000_000)
        add_pipe(pipe_first, pipe_next, pipe_to, room, nodes - 3 - i, nodes - 1, 1_000_000)
    for layer in range(layers - 1):
        for i in range(width * 12):
            a = layer * width + i % width
            b = (layer + 1) * width + random(seed, width)
            add_pipe(pipe_first, pipe_next, pipe_to, room, a, b, 1 + random(seed, 1000))
    print("3 max flow", max_flow(nodes, pipe_first, pipe_next, pipe_to, room, nodes - 2, nodes - 1))
    print("time 3", clock() - t)

    t = clock()
    streets = 131_072
    top = [0] * (2 * streets)
    added = [0] * (2 * streets)
    jams = 0
    for i in range(100_000):
        a = random(seed, streets)
        b = random(seed, streets)
        jam_add(top, added, 1, 0, streets, min(a, b), max(a, b) + 1, 1 + random(seed, 100))
        a = random(seed, streets)
        b = random(seed, streets)
        jams = (jams * 31 + jam_max(top, added, 1, 0, streets, min(a, b), max(a, b) + 1)) % 1_000_000_007
    print("4 traffic jams", jams)
    print("time 4", clock() - t)

    t = clock()
    trips = 100_000
    history = [random(seed, 1000) // 250 for _ in range(trips)]
    for i in range(5_000):
        history[70_000 + i] = history[20_000 + i]
    sorted = suffix_array(history, 4)
    order = 0
    for x in sorted:
        order = (order * 31 + x) % 1_000_000_007
    print("5 longest repeat", longest_repeat(history, sorted), order)
    print("time 5", clock() - t)

    t = clock()
    fares = 60_000
    ways = [0] * 131_072
    for i in range(fares):
        ways[i] = random(seed, 1000)
    by_hand = 0
    for i in range(fares):
        by_hand = (by_hand + ways[i] * ways[fares - 1 - i]) % 998244353
    transform(ways, False)
    for i in range(len(ways)):
        ways[i] = ways[i] * ways[i] % 998244353
    transform(ways, True)
    mixed = 0
    for x in ways:
        mixed = (mixed * 31 + x) % 1_000_000_007
    print("6 fares", mixed, str(ways[fares - 1] == by_hand).lower())
    print("time 6", clock() - t)

    t = clock()
    zones = 250
    m = [0.0] * (zones * zones)
    prices = [0.0] * zones
    for i in range(zones):
        for j in range(zones):
            m[i * zones + j] = float(random(seed, 2000) - 1000) / 100
        prices[i] = float(random(seed, 2000) - 1000)
    solve(zones, m, prices)
    sum = 0.0
    for x in prices:
        sum += x * x
    print("7 prices", int(sum * 1000))
    print("time 7", clock() - t)


main()
