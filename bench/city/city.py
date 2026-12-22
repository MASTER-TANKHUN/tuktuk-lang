# The same algorithms as city.tuk. Parts 5 and 7 lay out their memory by hand.
import sys
import time

sys.setrecursionlimit(10_000)
START = time.perf_counter()
FAR = 1_000_000_000_000


def clock():
    return time.perf_counter() - START


def random(seed, limit):
    seed[0] = (seed[0] * 1103515245 + 12345) % 2147483648
    return seed[0] // 8 % limit


# ---- 1. shortest paths


def heap_push(heap, value):
    heap.append(value)
    i = len(heap) - 1
    while i > 0:
        parent = (i - 1) // 2
        if heap[parent] <= value:
            break
        heap[i] = heap[parent]
        i = parent
    heap[i] = value


def heap_pop(heap):
    value = heap.pop()
    n = len(heap)
    if n == 0:
        return value
    top = heap[0]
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


def dijkstra(city, start):
    n = len(city)
    dist = [FAR] * n
    dist[start] = 0
    queue = [start]
    while queue:
        key = heap_pop(queue)
        u = key % n
        d = key // n
        if d > dist[u]:
            continue
        for to, cost in city[u]:
            through = d + cost
            if through < dist[to]:
                dist[to] = through
                heap_push(queue, through * n + to)
    return dist


# ---- 2. best tour


def best_tour(d):
    k = len(d)
    bit = [1] * (k + 1)
    for i in range(k):
        bit[i + 1] = bit[i] * 2
    sets = bit[k]
    has = [False] * (sets * k)
    for set in range(sets):
        for j in range(k):
            has[set * k + j] = set // bit[j] % 2 == 1
    best = [FAR] * (sets * k)
    best[k] = 0
    for set in range(1, sets):
        for last in range(k):
            so_far = best[set * k + last]
            if so_far == FAR:
                continue
            for stop in range(k):
                if has[set * k + stop]:
                    continue
                at = (set + bit[stop]) * k + stop
                best[at] = min(best[at], so_far + d[last][stop])
    answer = FAR
    for last in range(1, k):
        answer = min(answer, best[(sets - 1) * k + last] + d[last][0])
    return answer


# ---- 3. max flow


# A pipe is [to, room, back].
def add_pipe(pipes, a, b, room):
    pipes[a].append([b, room, len(pipes[b])])
    pipes[b].append([a, 0, len(pipes[a]) - 1])


def find_levels(pipes, s):
    level = [-1] * len(pipes)
    level[s] = 0
    queue = [s]
    read = 0
    while read < len(queue):
        u = queue[read]
        read += 1
        for to, room, _ in pipes[u]:
            if room > 0 and level[to] < 0:
                level[to] = level[u] + 1
                queue.append(to)
    return level


def send(pipes, now, level, u, t, amount):
    if u == t:
        return amount
    while now[u] < len(pipes[u]):
        to, room, back = pipes[u][now[u]]
        if room > 0 and level[to] == level[u] + 1:
            sent = send(pipes, now, level, to, t, min(amount, room))
            if sent > 0:
                pipes[u][now[u]][1] -= sent
                pipes[to][back][1] += sent
                return sent
        now[u] += 1
    return 0


def max_flow(pipes, s, t):
    total = 0
    while True:
        level = find_levels(pipes, s)
        if level[t] < 0:
            return total
        now = [0] * len(pipes)
        while True:
            sent = send(pipes, now, level, s, t, 1_000_000_000)
            if sent == 0:
                break
            total += sent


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
    city = [[] for _ in range(crossings)]
    for i in range(1, crossings + 60_000):
        a = i - 1 if i < crossings else random(seed, crossings)
        b = i if i < crossings else random(seed, crossings)
        cost = 1 + random(seed, 1000)
        city[a].append((b, cost))
        city[b].append((a, cost))
    stops = [random(seed, crossings) for _ in range(16)]
    between = []
    all = 0
    for start in stops:
        dist = dijkstra(city, start)
        between.append([dist[stop] for stop in stops])
        for x in dist:
            all = (all * 31 + x) % 1_000_000_007
    print("1 shortest paths", all)
    print("time 1", clock() - t)

    t = clock()
    print("2 best tour", best_tour(between))
    print("time 2", clock() - t)

    t = clock()
    layers = 60
    width = 60
    depot = layers * width
    airport = depot + 1
    pipes = [[] for _ in range(depot + 2)]
    for i in range(width):
        add_pipe(pipes, depot, i, 1_000_000)
        add_pipe(pipes, depot - 1 - i, airport, 1_000_000)
    for layer in range(layers - 1):
        for i in range(width * 12):
            a = layer * width + i % width
            b = (layer + 1) * width + random(seed, width)
            add_pipe(pipes, a, b, 1 + random(seed, 1000))
    print("3 max flow", max_flow(pipes, depot, airport))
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
