use std::fs;

#[derive(Default)]
pub struct Collector {
    previous_cpu: Option<(u64, u64)>,
    gpu: Option<crate::gpu::Gpu>,
    sums: [u32; 3],
    counts: [u32; 3],
    samples: u32,
}

fn cpu() -> Option<(u64, u64)> {
    let data = fs::read_to_string("/proc/stat").ok()?;
    let mut fields = data.lines().next()?.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }

    let mut total = 0u64;
    let mut idle = 0u64;

    for (i, field) in fields.take(8).enumerate() {
        let value = field.parse::<u64>().ok()?;
        total += value;

        if i == 3 || i == 4 {
            idle += value;
        }
    }

    Some((total, idle))
}

fn ram() -> Option<u32> {
    let data = fs::read_to_string("/proc/meminfo").ok()?;

    let read = |key: &str| -> Option<u64> {
        data.lines()
            .find_map(|line| line.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };

    let total = read("MemTotal:")?;
    let available = read("MemAvailable:")?;

    if total == 0 {
        return None;
    }

    Some(((total.saturating_sub(available) * 100 + total / 2) / total) as u32)
}

impl Collector {
    pub fn sample(&mut self) -> Option<String> {
        let current = cpu();

        let usage = match (self.previous_cpu, current) {
            (Some((pt, pi)), Some((ct, ci))) => {
                let total = ct.saturating_sub(pt);
                let idle = ci.saturating_sub(pi);

                if total > 0 {
                    Some(((total.saturating_sub(idle) * 100 + total / 2) / total) as u32)
                } else {
                    None
                }
            }
            _ => None,
        };

        self.previous_cpu = current;

        for (i, value) in [
            usage,
            ram(),
            self.gpu
                .get_or_insert_with(crate::gpu::Gpu::detect)
                .sample(),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(value) = value {
                self.sums[i] += value.min(100);
                self.counts[i] += 1;
            }
        }

        self.samples += 1;

        if self.samples < 3 {
            return None;
        }

        let values = std::array::from_fn::<_, 3, _>(|i| {
            if self.counts[i] == 0 {
                "-".to_owned()
            } else {
                ((self.sums[i] + self.counts[i] / 2) / self.counts[i]).to_string()
            }
        });

        self.samples = 0;
        self.sums = [0; 3];
        self.counts = [0; 3];

        Some(format!("STATS {} {} {}", values[0], values[1], values[2]))
    }
}
