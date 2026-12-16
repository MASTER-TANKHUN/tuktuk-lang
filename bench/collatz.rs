fn main() {
    let (mut best, mut longest) = (0i64, 0i64);
    for start in 1..std::hint::black_box(3_000_000i64) {
        let mut n = start;
        let mut steps = 0;
        while n != 1 {
            n = if n % 2 == 0 { n / 2 } else { 3 * n + 1 };
            steps += 1;
        }
        if steps > longest {
            longest = steps;
            best = start;
        }
    }
    println!("{best} {longest}");
}
