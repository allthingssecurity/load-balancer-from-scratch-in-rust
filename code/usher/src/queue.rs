//! A waiting room on paper: no network, only a clock that we move by hand.
use crate::dice::Dice;

/// Patients come by chance, one every `gap` minutes on average, and each
/// needs ten minutes, also on average. Gives back the average wait.
fn wait_with(doctors: usize, gap: f64, one_line: bool) -> f64 {
    let mut dice = Dice::new(1);
    let (mut now, mut waited) = (0.0, 0.0);
    let mut free_at = vec![0.0f64; doctors];
    let patients = 1_000_000;
    for _ in 0..patients {
        now += dice.wait(gap);
        let doctor = if one_line {
            // The first one who is free takes the next patient.
            (0..doctors).min_by(|a, b| free_at[*a].total_cmp(&free_at[*b]))
        } else {
            // Everybody picks a door and stays there.
            Some(dice.below(doctors))
        };
        let free = &mut free_at[doctor.unwrap()];
        let start = free.max(now);
        waited += start - now;
        *free = start + dice.wait(10.0);
    }
    waited / patients as f64
}

pub fn show() {
    println!("busy   one doctor   four doors   one desk for four");
    for busy in [50, 70, 80, 90, 95] {
        let share = busy as f64 / 100.0;
        let one = wait_with(1, 10.0 / share, true);
        let doors = wait_with(4, 2.5 / share, false);
        let desk = wait_with(4, 2.5 / share, true);
        println!(
            "{busy:>3}%  {one:>7.0} min  {doors:>7.0} min  {desk:>14.1} min"
        );
    }
}
