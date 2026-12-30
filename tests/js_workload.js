function checksum(n) {
    let a = 1;
    let b = 0;
    for (let i = 0; i < n; i++) {
        a = (a * 17 + i) % 65521;
        b = (b + a) % 65521;
    }
    return b;
}
checksum(100000);
