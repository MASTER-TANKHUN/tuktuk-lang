// The same algorithms as city.tuk. Parts 5 and 7 lay out their memory by hand.
use std::time::Instant;

fn random(seed: &mut i64, limit: i64) -> i64 {
    *seed = (*seed * 1103515245 + 12345) % 2147483648;
    *seed / 8 % limit
}

// ---- 1. shortest paths

fn heap_push(heap: &mut Vec<i64>, value: i64) {
    heap.push(value);
    let mut i = heap.len() - 1;
    while i > 0 {
        let parent = (i - 1) / 2;
        if heap[parent] <= value {
            break;
        }
        heap[i] = heap[parent];
        i = parent;
    }
    heap[i] = value;
}

fn heap_pop(heap: &mut Vec<i64>) -> i64 {
    let value = heap.pop().unwrap();
    let n = heap.len();
    if n == 0 {
        return value;
    }
    let top = heap[0];
    let mut i = 0;
    loop {
        let mut child = 2 * i + 1;
        if child >= n {
            break;
        }
        if child + 1 < n && heap[child + 1] < heap[child] {
            child += 1;
        }
        if heap[child] >= value {
            break;
        }
        heap[i] = heap[child];
        i = child;
    }
    heap[i] = value;
    top
}

struct Road {
    to: usize,
    cost: i64,
}

fn dijkstra(city: &[Vec<Road>], start: usize) -> Vec<i64> {
    let far = 1_000_000_000_000;
    let n = city.len() as i64;
    let mut dist = vec![far; city.len()];
    dist[start] = 0;
    let mut queue = vec![start as i64];
    while !queue.is_empty() {
        let key = heap_pop(&mut queue);
        let u = (key % n) as usize;
        let d = key / n;
        if d > dist[u] {
            continue;
        }
        for road in &city[u] {
            let through = d + road.cost;
            if through < dist[road.to] {
                dist[road.to] = through;
                heap_push(&mut queue, through * n + road.to as i64);
            }
        }
    }
    dist
}

// ---- 2. best tour

fn best_tour(d: &[Vec<i64>]) -> i64 {
    let far = 1_000_000_000_000;
    let k = d.len();
    let mut bit = vec![1usize; k + 1];
    for i in 0..k {
        bit[i + 1] = bit[i] * 2;
    }
    let sets = bit[k];
    let mut has = vec![false; sets * k];
    for set in 0..sets {
        for j in 0..k {
            has[set * k + j] = set / bit[j] % 2 == 1;
        }
    }
    let mut best = vec![far; sets * k];
    best[k] = 0;
    for set in 1..sets {
        for last in 0..k {
            let so_far = best[set * k + last];
            if so_far == far {
                continue;
            }
            for stop in 0..k {
                if has[set * k + stop] {
                    continue;
                }
                let at = (set + bit[stop]) * k + stop;
                best[at] = best[at].min(so_far + d[last][stop]);
            }
        }
    }
    let mut answer = far;
    for last in 1..k {
        answer = answer.min(best[(sets - 1) * k + last] + d[last][0]);
    }
    answer
}

// ---- 3. max flow

struct Pipe {
    to: usize,
    room: i64,
    back: usize,
}

fn add_pipe(pipes: &mut [Vec<Pipe>], a: usize, b: usize, room: i64) {
    let back = pipes[b].len();
    pipes[a].push(Pipe { to: b, room, back });
    let back = pipes[a].len() - 1;
    pipes[b].push(Pipe { to: a, room: 0, back });
}

fn find_levels(pipes: &[Vec<Pipe>], s: usize) -> Vec<i64> {
    let mut level = vec![-1; pipes.len()];
    level[s] = 0;
    let mut queue = vec![s];
    let mut read = 0;
    while read < queue.len() {
        let u = queue[read];
        read += 1;
        for pipe in &pipes[u] {
            if pipe.room > 0 && level[pipe.to] < 0 {
                level[pipe.to] = level[u] + 1;
                queue.push(pipe.to);
            }
        }
    }
    level
}

fn send(pipes: &mut [Vec<Pipe>], now: &mut [usize], level: &[i64], u: usize, t: usize, amount: i64) -> i64 {
    if u == t {
        return amount;
    }
    while now[u] < pipes[u].len() {
        let Pipe { to, room, back } = pipes[u][now[u]];
        if room > 0 && level[to] == level[u] + 1 {
            let sent = send(pipes, now, level, to, t, amount.min(room));
            if sent > 0 {
                pipes[u][now[u]].room -= sent;
                pipes[to][back].room += sent;
                return sent;
            }
        }
        now[u] += 1;
    }
    0
}

fn max_flow(pipes: &mut [Vec<Pipe>], s: usize, t: usize) -> i64 {
    let mut total = 0;
    loop {
        let level = find_levels(pipes, s);
        if level[t] < 0 {
            return total;
        }
        let mut now = vec![0; pipes.len()];
        loop {
            let sent = send(pipes, &mut now, &level, s, t, 1_000_000_000);
            if sent == 0 {
                break;
            }
            total += sent;
        }
    }
}

// ---- 4. traffic jams

#[allow(clippy::too_many_arguments)]
fn jam_add(top: &mut [i64], added: &mut [i64], node: usize, l: i64, r: i64, from: i64, to: i64, amount: i64) {
    if to <= l || r <= from {
        return;
    }
    if from <= l && r <= to {
        top[node] += amount;
        added[node] += amount;
        return;
    }
    let middle = (l + r) / 2;
    jam_add(top, added, 2 * node, l, middle, from, to, amount);
    jam_add(top, added, 2 * node + 1, middle, r, from, to, amount);
    top[node] = top[2 * node].max(top[2 * node + 1]) + added[node];
}

fn jam_max(top: &[i64], added: &[i64], node: usize, l: i64, r: i64, from: i64, to: i64) -> i64 {
    if to <= l || r <= from {
        return 0;
    }
    if from <= l && r <= to {
        return top[node];
    }
    let middle = (l + r) / 2;
    let left = jam_max(top, added, 2 * node, l, middle, from, to);
    let right = jam_max(top, added, 2 * node + 1, middle, r, from, to);
    left.max(right) + added[node]
}

// ---- 5. longest repeat

fn suffix_array(s: &[i64], letters: usize) -> Vec<i64> {
    let n = s.len();
    let mut sorted = vec![0i64; n];
    let mut count = vec![0i64; letters.max(n) + 1];
    let mut rank = vec![0i64; n];
    let mut second = vec![0i64; n];
    let mut kinds = letters;
    for i in 0..n {
        rank[i] = s[i];
        count[s[i] as usize] += 1;
    }
    for i in 1..kinds {
        count[i] += count[i - 1];
    }
    for i in (0..n).rev() {
        let r = rank[i] as usize;
        count[r] -= 1;
        sorted[count[r] as usize] = i as i64;
    }
    let mut width = 1;
    while width < n {
        let mut p = 0;
        for i in n - width..n {
            second[p] = i as i64;
            p += 1;
        }
        for i in 0..n {
            if sorted[i] >= width as i64 {
                second[p] = sorted[i] - width as i64;
                p += 1;
            }
        }
        count[..kinds].fill(0);
        for i in 0..n {
            count[rank[i] as usize] += 1;
        }
        for i in 1..kinds {
            count[i] += count[i - 1];
        }
        for back in (0..n).rev() {
            let i = second[back];
            let r = rank[i as usize] as usize;
            count[r] -= 1;
            sorted[count[r] as usize] = i;
        }
        std::mem::swap(&mut rank, &mut second);
        let old = &second;
        rank[sorted[0] as usize] = 0;
        kinds = 1;
        for i in 1..n {
            let a = sorted[i - 1] as usize;
            let b = sorted[i] as usize;
            let a_next = if a + width < n { old[a + width] } else { -1 };
            let b_next = if b + width < n { old[b + width] } else { -1 };
            if old[a] != old[b] || a_next != b_next {
                kinds += 1;
            }
            rank[b] = kinds as i64 - 1;
        }
        if kinds == n {
            break;
        }
        width *= 2;
    }
    sorted
}

fn longest_repeat(s: &[i64], sorted: &[i64]) -> usize {
    let n = s.len();
    let mut rank = vec![0i64; n];
    for i in 0..n {
        rank[sorted[i] as usize] = i as i64;
    }
    let mut same = 0;
    let mut longest = 0;
    for i in 0..n {
        if rank[i] == 0 {
            same = 0;
            continue;
        }
        let j = sorted[rank[i] as usize - 1] as usize;
        while i + same < n && j + same < n && s[i + same] == s[j + same] {
            same += 1;
        }
        longest = longest.max(same);
        if same > 0 {
            same -= 1;
        }
    }
    longest
}

// ---- 6. fares

fn power(mut base: i64, mut times: i64) -> i64 {
    let mut result = 1;
    while times > 0 {
        if times % 2 == 1 {
            result = result * base % 998244353;
        }
        base = base * base % 998244353;
        times /= 2;
    }
    result
}

fn transform(a: &mut [i64], backwards: bool) {
    let n = a.len();
    let mut swap = vec![0usize; n];
    for i in 1..n {
        swap[i] = swap[i / 2] / 2 + i % 2 * (n / 2);
        if i < swap[i] {
            a.swap(i, swap[i]);
        }
    }
    let mut size = 2;
    while size <= n {
        let mut root = power(3, 998244352 / size as i64);
        if backwards {
            root = power(root, 998244351);
        }
        let half = size / 2;
        let mut start = 0;
        while start < n {
            let mut w = 1;
            for j in start..start + half {
                let u = a[j];
                let v = a[j + half] * w % 998244353;
                let mut sum = u + v;
                if sum >= 998244353 {
                    sum -= 998244353;
                }
                let mut difference = u - v;
                if difference < 0 {
                    difference += 998244353;
                }
                a[j] = sum;
                a[j + half] = difference;
                w = w * root % 998244353;
            }
            start += size;
        }
        size *= 2;
    }
    if backwards {
        let scale = power(n as i64, 998244351);
        for x in a {
            *x = *x * scale % 998244353;
        }
    }
}

// ---- 7. prices

fn solve(n: usize, m: &mut [f64], b: &mut [f64]) {
    for column in 0..n {
        let mut pivot = column;
        for row in column + 1..n {
            if m[row * n + column].abs() > m[pivot * n + column].abs() {
                pivot = row;
            }
        }
        for j in 0..n {
            m.swap(column * n + j, pivot * n + j);
        }
        b.swap(column, pivot);
        for row in column + 1..n {
            let f = m[row * n + column] / m[column * n + column];
            for j in column..n {
                m[row * n + j] -= f * m[column * n + j];
            }
            b[row] -= f * b[column];
        }
    }
    for row in (0..n).rev() {
        let mut sum = b[row];
        for j in row + 1..n {
            sum -= m[row * n + j] * b[j];
        }
        b[row] = sum / m[row * n + row];
    }
}

// ---- the whole city

fn main() {
    let mut seed = 20261215i64;
    let seed = &mut seed;

    let t = Instant::now();
    let crossings = 20_000i64;
    let mut city: Vec<Vec<Road>> = (0..crossings).map(|_| Vec::new()).collect();
    for i in 1..crossings + 60_000 {
        let a = if i < crossings { i - 1 } else { random(seed, crossings) } as usize;
        let b = if i < crossings { i } else { random(seed, crossings) } as usize;
        let cost = 1 + random(seed, 1000);
        city[a].push(Road { to: b, cost });
        city[b].push(Road { to: a, cost });
    }
    let stops: Vec<usize> = (0..16).map(|_| random(seed, crossings) as usize).collect();
    let mut between = Vec::new();
    let mut all = 0;
    for &start in &stops {
        let dist = dijkstra(&city, start);
        between.push(stops.iter().map(|&stop| dist[stop]).collect::<Vec<i64>>());
        for x in dist {
            all = (all * 31 + x) % 1_000_000_007;
        }
    }
    println!("1 shortest paths {all}");
    println!("time 1 {}", t.elapsed().as_secs_f64());

    let t = Instant::now();
    println!("2 best tour {}", best_tour(&between));
    println!("time 2 {}", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let (layers, width) = (60, 60);
    let depot = layers * width;
    let airport = depot + 1;
    let mut pipes: Vec<Vec<Pipe>> = (0..depot + 2).map(|_| Vec::new()).collect();
    for i in 0..width {
        add_pipe(&mut pipes, depot, i, 1_000_000);
        add_pipe(&mut pipes, depot - 1 - i, airport, 1_000_000);
    }
    for layer in 0..layers - 1 {
        for i in 0..width * 12 {
            let a = layer * width + i % width;
            let b = (layer + 1) * width + random(seed, width as i64) as usize;
            add_pipe(&mut pipes, a, b, 1 + random(seed, 1000));
        }
    }
    println!("3 max flow {}", max_flow(&mut pipes, depot, airport));
    println!("time 3 {}", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let streets = 131_072i64;
    let mut top = vec![0; 2 * streets as usize];
    let mut added = vec![0; 2 * streets as usize];
    let mut jams = 0;
    for _ in 0..100_000 {
        let (a, b) = (random(seed, streets), random(seed, streets));
        let amount = 1 + random(seed, 100);
        jam_add(&mut top, &mut added, 1, 0, streets, a.min(b), a.max(b) + 1, amount);
        let (a, b) = (random(seed, streets), random(seed, streets));
        jams = (jams * 31 + jam_max(&top, &added, 1, 0, streets, a.min(b), a.max(b) + 1)) % 1_000_000_007;
    }
    println!("4 traffic jams {jams}");
    println!("time 4 {}", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let trips = 100_000;
    let mut history: Vec<i64> = (0..trips).map(|_| random(seed, 1000) / 250).collect();
    for i in 0..5_000 {
        history[70_000 + i] = history[20_000 + i];
    }
    let sorted = suffix_array(&history, 4);
    let mut order = 0;
    for x in &sorted {
        order = (order * 31 + x) % 1_000_000_007;
    }
    println!("5 longest repeat {} {order}", longest_repeat(&history, &sorted));
    println!("time 5 {}", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let fares = 60_000;
    let mut ways = vec![0i64; 131_072];
    for way in &mut ways[..fares] {
        *way = random(seed, 1000);
    }
    let mut by_hand = 0;
    for i in 0..fares {
        by_hand = (by_hand + ways[i] * ways[fares - 1 - i]) % 998244353;
    }
    transform(&mut ways, false);
    for x in &mut ways {
        *x = *x * *x % 998244353;
    }
    transform(&mut ways, true);
    let mut mixed = 0;
    for x in &ways {
        mixed = (mixed * 31 + x) % 1_000_000_007;
    }
    println!("6 fares {mixed} {}", ways[fares - 1] == by_hand);
    println!("time 6 {}", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let zones = 250;
    let mut m = vec![0.0; zones * zones];
    let mut prices = vec![0.0; zones];
    for i in 0..zones {
        for j in 0..zones {
            m[i * zones + j] = (random(seed, 2000) - 1000) as f64 / 100.0;
        }
        prices[i] = (random(seed, 2000) - 1000) as f64;
    }
    solve(zones, &mut m, &mut prices);
    let mut sum = 0.0;
    for x in &prices {
        sum += x * x;
    }
    println!("7 prices {}", (sum * 1000.0) as i64);
    println!("time 7 {}", t.elapsed().as_secs_f64());
}
