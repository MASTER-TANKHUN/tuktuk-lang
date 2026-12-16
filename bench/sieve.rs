fn main() {
    let n: i64 = std::hint::black_box(50_000_000);
    let mut prime = vec![true; n as usize + 1];
    let mut i = 2;
    while i * i <= n {
        if prime[i as usize] {
            let mut k = i * i;
            while k <= n {
                prime[k as usize] = false;
                k += i;
            }
        }
        i += 1;
    }
    let mut count = 0i64;
    for i in 2..n + 1 {
        if prime[i as usize] {
            count += 1;
        }
    }
    println!("{count}");
}
