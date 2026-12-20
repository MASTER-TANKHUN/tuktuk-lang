// The same algorithms as city.tuk, with the roads and pipes as chains in flat lists.
package main

import (
	"fmt"
	"math"
	"time"
)

func random(seed *int, limit int) int {
	*seed = (*seed*1103515245 + 12345) % 2147483648
	return *seed / 8 % limit
}

// ---- 1. shortest paths

func heapPush(heap []int, size *int, value int) {
	i := *size
	*size++
	for i > 0 {
		parent := (i - 1) / 2
		if heap[parent] <= value {
			break
		}
		heap[i] = heap[parent]
		i = parent
	}
	heap[i] = value
}

func heapPop(heap []int, size *int) int {
	top := heap[0]
	*size--
	n := *size
	value := heap[n]
	i := 0
	for {
		child := 2*i + 1
		if child >= n {
			break
		}
		if child+1 < n && heap[child+1] < heap[child] {
			child++
		}
		if heap[child] >= value {
			break
		}
		heap[i] = heap[child]
		i = child
	}
	heap[i] = value
	return top
}

type roads struct {
	first, next, to, cost []int
}

func newRoads(n int) *roads {
	return &roads{first: filled(n, -1)}
}

func filled(n, value int) []int {
	list := make([]int, n)
	for i := range list {
		list[i] = value
	}
	return list
}

func (r *roads) add(a, b, c int) {
	r.to = append(r.to, b)
	r.cost = append(r.cost, c)
	r.next = append(r.next, r.first[a])
	r.first[a] = len(r.to) - 1
}

func (r *roads) addPipe(a, b, c int) {
	r.add(a, b, c)
	r.add(b, a, 0)
}

func dijkstra(n int, r *roads, start int, heap []int) []int {
	dist := filled(n, 1_000_000_000_000)
	size := 0
	dist[start] = 0
	heapPush(heap, &size, start)
	for size > 0 {
		key := heapPop(heap, &size)
		u := key % n
		d := key / n
		if d > dist[u] {
			continue
		}
		for e := r.first[u]; e >= 0; e = r.next[e] {
			v := r.to[e]
			through := d + r.cost[e]
			if through < dist[v] {
				dist[v] = through
				heapPush(heap, &size, through*n+v)
			}
		}
	}
	return dist
}

// ---- 2. best tour

func bestTour(k int, d []int) int {
	const far = 1_000_000_000_000
	bit := filled(k+1, 1)
	for i := 0; i < k; i++ {
		bit[i+1] = bit[i] * 2
	}
	sets := bit[k]
	has := make([]bool, sets*k)
	for set := 0; set < sets; set++ {
		for j := 0; j < k; j++ {
			has[set*k+j] = set/bit[j]%2 == 1
		}
	}
	best := filled(sets*k, far)
	best[k] = 0
	for set := 1; set < sets; set++ {
		for last := 0; last < k; last++ {
			soFar := best[set*k+last]
			if soFar == far {
				continue
			}
			for stop := 0; stop < k; stop++ {
				if has[set*k+stop] {
					continue
				}
				at := (set+bit[stop])*k + stop
				total := soFar + d[last*k+stop]
				if total < best[at] {
					best[at] = total
				}
			}
		}
	}
	answer := far
	for last := 1; last < k; last++ {
		answer = min(answer, best[(sets-1)*k+last]+d[last*k])
	}
	return answer
}

// ---- 3. max flow

func findLevels(r *roads, level, queue []int, s, t int) bool {
	for i := range level {
		level[i] = -1
	}
	level[s] = 0
	queue[0] = s
	read, write := 0, 1
	for read < write {
		u := queue[read]
		read++
		for e := r.first[u]; e >= 0; e = r.next[e] {
			v := r.to[e]
			if r.cost[e] > 0 && level[v] < 0 {
				level[v] = level[u] + 1
				queue[write] = v
				write++
			}
		}
	}
	return level[t] >= 0
}

func send(u, t, amount int, now []int, r *roads, level []int) int {
	if u == t {
		return amount
	}
	for now[u] >= 0 {
		e := now[u]
		v := r.to[e]
		if r.cost[e] > 0 && level[v] == level[u]+1 {
			sent := send(v, t, min(amount, r.cost[e]), now, r, level)
			if sent > 0 {
				r.cost[e] -= sent
				if e%2 == 0 {
					r.cost[e+1] += sent
				} else {
					r.cost[e-1] += sent
				}
				return sent
			}
		}
		now[u] = r.next[e]
	}
	return 0
}

func maxFlow(n int, r *roads, s, t int) int {
	level := make([]int, n)
	queue := make([]int, n)
	now := make([]int, n)
	total := 0
	for findLevels(r, level, queue, s, t) {
		copy(now, r.first)
		for {
			sent := send(s, t, 1_000_000_000, now, r, level)
			if sent == 0 {
				break
			}
			total += sent
		}
	}
	return total
}

// ---- 4. traffic jams

func jamAdd(top, added []int, node, l, r, from, to, amount int) {
	if to <= l || r <= from {
		return
	}
	if from <= l && r <= to {
		top[node] += amount
		added[node] += amount
		return
	}
	middle := (l + r) / 2
	jamAdd(top, added, 2*node, l, middle, from, to, amount)
	jamAdd(top, added, 2*node+1, middle, r, from, to, amount)
	top[node] = max(top[2*node], top[2*node+1]) + added[node]
}

func jamMax(top, added []int, node, l, r, from, to int) int {
	if to <= l || r <= from {
		return 0
	}
	if from <= l && r <= to {
		return top[node]
	}
	middle := (l + r) / 2
	left := jamMax(top, added, 2*node, l, middle, from, to)
	right := jamMax(top, added, 2*node+1, middle, r, from, to)
	return max(left, right) + added[node]
}

// ---- 5. longest repeat

func suffixArray(s []int, letters int) []int {
	n := len(s)
	sorted := make([]int, n)
	count := make([]int, max(letters, n)+1)
	rank := make([]int, n)
	second := make([]int, n)
	kinds := letters
	for i := 0; i < n; i++ {
		rank[i] = s[i]
		count[s[i]]++
	}
	for i := 1; i < kinds; i++ {
		count[i] += count[i-1]
	}
	for i := n - 1; i >= 0; i-- {
		count[rank[i]]--
		sorted[count[rank[i]]] = i
	}
	for width := 1; width < n; width *= 2 {
		p := 0
		for i := n - width; i < n; i++ {
			second[p] = i
			p++
		}
		for i := 0; i < n; i++ {
			if sorted[i] >= width {
				second[p] = sorted[i] - width
				p++
			}
		}
		for i := 0; i < kinds; i++ {
			count[i] = 0
		}
		for i := 0; i < n; i++ {
			count[rank[i]]++
		}
		for i := 1; i < kinds; i++ {
			count[i] += count[i-1]
		}
		for back := n - 1; back >= 0; back-- {
			i := second[back]
			count[rank[i]]--
			sorted[count[rank[i]]] = i
		}
		rank, second = second, rank
		old := second
		rank[sorted[0]] = 0
		kinds = 1
		for i := 1; i < n; i++ {
			a := sorted[i-1]
			b := sorted[i]
			aNext, bNext := -1, -1
			if a+width < n {
				aNext = old[a+width]
			}
			if b+width < n {
				bNext = old[b+width]
			}
			if old[a] != old[b] || aNext != bNext {
				kinds++
			}
			rank[b] = kinds - 1
		}
		if kinds == n {
			break
		}
	}
	return sorted
}

func longestRepeat(s, sorted []int) int {
	n := len(s)
	rank := make([]int, n)
	for i := 0; i < n; i++ {
		rank[sorted[i]] = i
	}
	same, longest := 0, 0
	for i := 0; i < n; i++ {
		if rank[i] == 0 {
			same = 0
			continue
		}
		j := sorted[rank[i]-1]
		for i+same < n && j+same < n && s[i+same] == s[j+same] {
			same++
		}
		longest = max(longest, same)
		if same > 0 {
			same--
		}
	}
	return longest
}

// ---- 6. fares

func power(base, times int) int {
	result := 1
	for times > 0 {
		if times%2 == 1 {
			result = result * base % 998244353
		}
		base = base * base % 998244353
		times /= 2
	}
	return result
}

func transform(a []int, backwards bool) {
	n := len(a)
	swap := make([]int, n)
	for i := 1; i < n; i++ {
		swap[i] = swap[i/2]/2 + i%2*(n/2)
		if i < swap[i] {
			a[i], a[swap[i]] = a[swap[i]], a[i]
		}
	}
	for size := 2; size <= n; size *= 2 {
		root := power(3, 998244352/size)
		if backwards {
			root = power(root, 998244351)
		}
		half := size / 2
		for start := 0; start < n; start += size {
			w := 1
			for j := start; j < start+half; j++ {
				u := a[j]
				v := a[j+half] * w % 998244353
				sum := u + v
				if sum >= 998244353 {
					sum -= 998244353
				}
				difference := u - v
				if difference < 0 {
					difference += 998244353
				}
				a[j] = sum
				a[j+half] = difference
				w = w * root % 998244353
			}
		}
	}
	if backwards {
		scale := power(n, 998244351)
		for i := range a {
			a[i] = a[i] * scale % 998244353
		}
	}
}

// ---- 7. prices

func solve(n int, m, b []float64) {
	for column := 0; column < n; column++ {
		pivot := column
		for row := column + 1; row < n; row++ {
			if math.Abs(m[row*n+column]) > math.Abs(m[pivot*n+column]) {
				pivot = row
			}
		}
		for j := 0; j < n; j++ {
			m[column*n+j], m[pivot*n+j] = m[pivot*n+j], m[column*n+j]
		}
		b[column], b[pivot] = b[pivot], b[column]
		for row := column + 1; row < n; row++ {
			f := m[row*n+column] / m[column*n+column]
			for j := column; j < n; j++ {
				m[row*n+j] -= f * m[column*n+j]
			}
			b[row] -= f * b[column]
		}
	}
	for row := n - 1; row >= 0; row-- {
		sum := b[row]
		for j := row + 1; j < n; j++ {
			sum -= m[row*n+j] * b[j]
		}
		b[row] = sum / m[row*n+row]
	}
}

// ---- the whole city

func main() {
	start := 20261215
	seed := &start

	t := time.Now()
	crossings, roadCount := 20_000, 60_000
	city := newRoads(crossings)
	for i := 1; i < crossings+roadCount; i++ {
		a, b := i-1, i
		if i >= crossings {
			a = random(seed, crossings)
			b = random(seed, crossings)
		}
		c := 1 + random(seed, 1000)
		city.add(a, b, c)
		city.add(b, a, c)
	}
	k := 16
	stops := make([]int, k)
	for i := range stops {
		stops[i] = random(seed, crossings)
	}
	heap := make([]int, len(city.to)+1)
	between := make([]int, k*k)
	all := 0
	for i := 0; i < k; i++ {
		dist := dijkstra(crossings, city, stops[i], heap)
		for j := 0; j < k; j++ {
			between[i*k+j] = dist[stops[j]]
		}
		for _, x := range dist {
			all = (all*31 + x) % 1_000_000_007
		}
	}
	fmt.Println("1 shortest paths", all)
	fmt.Println("time 1", time.Since(t).Seconds())

	t = time.Now()
	fmt.Println("2 best tour", bestTour(k, between))
	fmt.Println("time 2", time.Since(t).Seconds())

	t = time.Now()
	layers, width := 60, 60
	nodes := layers*width + 2
	pipes := newRoads(nodes)
	for i := 0; i < width; i++ {
		pipes.addPipe(nodes-2, i, 1_000_000)
		pipes.addPipe(nodes-3-i, nodes-1, 1_000_000)
	}
	for layer := 0; layer < layers-1; layer++ {
		for i := 0; i < width*12; i++ {
			a := layer*width + i%width
			b := (layer+1)*width + random(seed, width)
			pipes.addPipe(a, b, 1+random(seed, 1000))
		}
	}
	fmt.Println("3 max flow", maxFlow(nodes, pipes, nodes-2, nodes-1))
	fmt.Println("time 3", time.Since(t).Seconds())

	t = time.Now()
	streets := 131_072
	top := make([]int, 2*streets)
	added := make([]int, 2*streets)
	jams := 0
	for i := 0; i < 100_000; i++ {
		a := random(seed, streets)
		b := random(seed, streets)
		jamAdd(top, added, 1, 0, streets, min(a, b), max(a, b)+1, 1+random(seed, 100))
		a = random(seed, streets)
		b = random(seed, streets)
		jams = (jams*31 + jamMax(top, added, 1, 0, streets, min(a, b), max(a, b)+1)) % 1_000_000_007
	}
	fmt.Println("4 traffic jams", jams)
	fmt.Println("time 4", time.Since(t).Seconds())

	t = time.Now()
	history := make([]int, 100_000)
	for i := range history {
		history[i] = random(seed, 1000) / 250
	}
	for i := 0; i < 5_000; i++ {
		history[70_000+i] = history[20_000+i]
	}
	sorted := suffixArray(history, 4)
	order := 0
	for _, x := range sorted {
		order = (order*31 + x) % 1_000_000_007
	}
	fmt.Println("5 longest repeat", longestRepeat(history, sorted), order)
	fmt.Println("time 5", time.Since(t).Seconds())

	t = time.Now()
	fares := 60_000
	ways := make([]int, 131_072)
	for i := 0; i < fares; i++ {
		ways[i] = random(seed, 1000)
	}
	byHand := 0
	for i := 0; i < fares; i++ {
		byHand = (byHand + ways[i]*ways[fares-1-i]) % 998244353
	}
	transform(ways, false)
	for i := range ways {
		ways[i] = ways[i] * ways[i] % 998244353
	}
	transform(ways, true)
	mixed := 0
	for _, x := range ways {
		mixed = (mixed*31 + x) % 1_000_000_007
	}
	fmt.Println("6 fares", mixed, ways[fares-1] == byHand)
	fmt.Println("time 6", time.Since(t).Seconds())

	t = time.Now()
	zones := 250
	m := make([]float64, zones*zones)
	prices := make([]float64, zones)
	for i := 0; i < zones; i++ {
		for j := 0; j < zones; j++ {
			m[i*zones+j] = float64(random(seed, 2000)-1000) / 100
		}
		prices[i] = float64(random(seed, 2000) - 1000)
	}
	solve(zones, m, prices)
	sum := 0.0
	for _, x := range prices {
		sum += x * x
	}
	fmt.Println("7 prices", int(sum*1000))
	fmt.Println("time 7", time.Since(t).Seconds())
}
