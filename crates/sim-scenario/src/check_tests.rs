//! Every kind of assertion against recordings written by hand.
//!
//! A wave is a list of changes such as `L 10H 20L`, with times in microseconds. `L`, `H`, `Z`
//! and `X` are levels, `!` is contention, `?` is a gap and `1650mV` is a voltage.

use super::*;
use crate::Assertion;
use Verdict::{Fail, Inconclusive, Pass};
use sim_nets::Logic;
use sim_trace::{Channel, Point};

const US: u64 = 1_000_000;

fn state(text: &str) -> Option<State> {
    Some(match text {
        "L" => State::digital(Logic::Low),
        "H" => State::digital(Logic::High),
        "Z" => State::digital(Logic::HighZ),
        "X" => State::digital(Logic::Unknown),
        "!" => State {
            contention: true,
            ..State::digital(Logic::Unknown)
        },
        "?" => return None,
        volts => State {
            microvolts: Some(volts.parse::<crate::Volts>().unwrap().0),
            ..State::digital(Logic::Unknown)
        },
    })
}

fn wave(text: &str, end: u64) -> Wave {
    let mut words = text.split(' ');
    let initial = state(words.next().unwrap());
    let point = |(i, word): (usize, &str)| {
        // The time ends at `@` when the value itself begins with a digit.
        let split = word
            .find('@')
            .unwrap_or_else(|| word.find(|c: char| !c.is_ascii_digit()).unwrap());
        let (us, value) = word.split_at(split);
        Point {
            time: SimTime(us.parse::<u64>().unwrap() * US),
            seq: i as u64,
            state: state(value.trim_start_matches('@')),
        }
    };
    Wave {
        start: SimTime::ZERO,
        end: SimTime(end * US + 1),
        initial,
        points: words.enumerate().map(point).collect(),
    }
}

/// A recording that ran to 100 us.
fn record(signals: &[(&str, &str)]) -> Record {
    until(100, signals)
}
fn until(end: u64, signals: &[(&str, &str)]) -> Record {
    let channel = |(name, text): &(&str, &str)| Channel {
        name: (*name).into(),
        wave: wave(text, end),
    };
    Record {
        trace: Trace {
            channels: signals.iter().map(channel).collect(),
        },
        frames: BTreeMap::new(),
        end: SimTime(end * US + 1),
        resets: vec![],
        complete: true,
    }
}

/// Reference: Req: MCU-007, SAFE-001, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn resets() {
    let mut r = record(&[]);
    let all = |count: &str| format!("resets: {{device: dut, count: {count}}}");
    expect(&all("0"), &r, Pass, "no reset");
    expect(&all("1"), &r, Fail, "no reset");
    let entry = |cause: &str, count| ResetCount {
        device: "dut".into(),
        kind: "destructive".into(),
        cause: cause.into(),
        count,
        first: SimTime(20 * US),
        last: SimTime(40 * US),
    };
    r.resets = vec![entry("time-out of SWT_0", 2), entry("reset pin", 1)];
    let one = "2 destructive by time-out of SWT_0, first at 20 us";
    let both = format!("{one}; 1 destructive by reset pin, first at 20 us");
    let by = "resets: {device: dut, cause: SWT_0, count: 2}";
    expect(&all("0"), &r, Fail, &both);
    expect(&all("3"), &r, Pass, &both);
    expect(by, &r, Pass, one);
    // A run that ended early can still get more resets.
    r.complete = false;
    expect(by, &r, Inconclusive, one);
    expect(&all("2"), &r, Fail, &both);
}

fn outcome(check: &str, record: &Record) -> Outcome {
    let a: Assertion = serde_saphyr::from_str(&format!("{{id: a, {check}}}")).unwrap();
    evaluate(&a.kind, record)
}

#[track_caller]
fn expect(check: &str, record: &Record, verdict: Verdict, observed: &str) {
    let o = outcome(check, record);
    assert_eq!(
        (o.verdict, o.observed.as_str()),
        (verdict, observed),
        "{check}"
    );
}

/// Reference: Req: SCN-008, SCN-013, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn level_at() {
    let r = record(&[("a", "L 10H 20X 30Z 40! 50? 60H")]);
    let at = |us: u32, want: &str| format!("level_at: {{signal: a, at: {us}us, equals: {want}}}");
    expect(&at(9, "low"), &r, Pass, "low");
    // The state at a time includes the changes at that time.
    expect(&at(10, "high"), &r, Pass, "high");
    expect(&at(10, "low"), &r, Fail, "high");
    expect(&at(30, "high-z"), &r, Pass, "high-z");
    expect(&at(30, "low"), &r, Fail, "high-z");
    expect(&at(10, "high-z"), &r, Fail, "high");
    expect(&at(20, "high"), &r, Inconclusive, "the level is unknown");
    let fight = "drivers contend, so the level is unknown";
    expect(&at(40, "low"), &r, Inconclusive, fight);
    expect(
        &at(50, "low"),
        &r,
        Inconclusive,
        "the signal is not observed",
    );
    expect(&at(100, "high"), &r, Pass, "high");
    let early = until(80, &[("a", "L")]);
    expect(
        &at(81, "low"),
        &early,
        Inconclusive,
        "the signal is not observed",
    );
    let other = record(&[("b", "L")]);
    expect(
        &at(1, "low"),
        &other,
        Inconclusive,
        "the signal is not observed",
    );
}

#[test]
fn voltage_at_its_tolerance() {
    let r = record(&[("a", "L 10@1650mV 20@1683mV 30@1684mV")]);
    let at = |us: u32, tolerance: &str| {
        format!("level_at: {{signal: a, at: {us}us, equals: 1.65V, tolerance: {tolerance}}}")
    };
    expect(&at(10, "0%"), &r, Pass, "1.65 V");
    // 2 % of 1.65 V is 33 mV.
    expect(&at(20, "2%"), &r, Pass, "1.65 V");
    expect(&at(30, "2%"), &r, Fail, "1.684 V");
    expect(&at(20, "33mV"), &r, Pass, "1.65 V");
    expect(&at(20, "32.999mV"), &r, Fail, "1.683 V");
    expect(&at(5, "2%"), &r, Inconclusive, "no voltage is known");
    let analog = "the signal is analog and has no known digital level";
    let digital = "level_at: {signal: a, at: 10us, equals: high}";
    expect(digital, &r, Inconclusive, analog);
}

/// Reference: Req: SCN-008, SCN-013, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn level_throughout() {
    let r = record(&[("a", "L 10H 20L")]);
    let check = |interval: &str| {
        format!("level_throughout: {{signal: a, between: {interval}, equals: high}}")
    };
    // Closed at the start, open at the end.
    expect(&check("[10us, 20us]"), &r, Pass, "high throughout");
    let closed = check("{from: 10us, to: 20us, include_end: true}");
    expect(&closed, &r, Fail, "low at 20 us");
    expect(&check("[9us, 20us]"), &r, Fail, "low at 9 us");
    expect(&check("[10us, 20.000001us]"), &r, Fail, "low at 20 us");

    let r = record(&[("a", "H 30X 40H 60L")]);
    let doubt = "the level is unknown at 30 us";
    expect(&check("[10us, 50us]"), &r, Inconclusive, doubt);
    // A violation that was seen outweighs the unknown part.
    expect(&check("[10us, 70us]"), &r, Fail, "low at 60 us");
    let glitch = record(&[("a", "H 30L 30H")]);
    expect(&check("[10us, 50us]"), &glitch, Fail, "low at 30 us");
    let gap = record(&[("a", "H 30? 40H")]);
    let doubt = "the signal is not observed at 30 us";
    expect(&check("[10us, 50us]"), &gap, Inconclusive, doubt);
    let early = until(40, &[("a", "H")]);
    let doubt = "the signal is not observed at 40.000001 us";
    expect(&check("[10us, 50us]"), &early, Inconclusive, doubt);
    let unknown_start = record(&[("a", "X 20H")]);
    let doubt = "the level is unknown at 10 us";
    expect(&check("[10us, 50us]"), &unknown_start, Inconclusive, doubt);
}

/// Reference: Req: SCN-009, SCN-011, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn edge_count_and_no_edge() {
    let r = record(&[("a", "L 10H 20L 30H 40L 50H")]);
    let count = |interval: &str, edge: &str, count: &str| {
        format!("edge_count: {{signal: a, between: {interval}, edge: {edge}, count: {count}}}")
    };
    // The edge at 10 us counts and the one at 50 us does not.
    expect(&count("[10us, 50us]", "any", "4"), &r, Pass, "4 edges");
    expect(&count("[10us, 50us]", "rising", "2"), &r, Pass, "2 edges");
    expect(&count("[10us, 50us]", "falling", "3"), &r, Fail, "2 edges");
    expect(&count("[10us, 50us]", "any", "3"), &r, Fail, "4 edges");
    expect(
        &count("[0us, 60us]", "any", "{min: 5, max: 6}"),
        &r,
        Pass,
        "5 edges",
    );
    expect(
        &count("[0us, 60us]", "any", "{max: 5}"),
        &r,
        Pass,
        "5 edges",
    );
    expect(
        &count("[0us, 60us]", "any", "{min: 6}"),
        &r,
        Fail,
        "5 edges",
    );

    let x = record(&[("a", "L 10H 20X 30H 40L")]);
    let doubt = "2 edges, but the level is unknown at 20 us";
    expect(&count("[0us, 60us]", "any", "2"), &x, Inconclusive, doubt);
    expect(&count("[0us, 60us]", "any", "1"), &x, Fail, "2 edges");
    let z = record(&[("a", "Z 10L")]);
    let doubt = "0 edges, but the level is high-z at 0 ps";
    expect(&count("[0us, 60us]", "any", "0"), &z, Inconclusive, doubt);
    expect(&count("[10us, 60us]", "any", "0"), &z, Pass, "0 edges");

    let none =
        |interval: &str, edge: &str| format!("no_edge: {{signal: a, between: {interval}{edge}}}");
    expect(&none("[11us, 20us]", ""), &r, Pass, "0 edges");
    expect(&none("[11us, 21us]", ""), &r, Fail, "1 edges");
    expect(&none("[11us, 21us]", ", edge: rising"), &r, Pass, "0 edges");
    let gap = record(&[("a", "L 10? 20L")]);
    let doubt = "0 edges, but the level is not observed at 10 us";
    expect(&none("[0us, 30us]", ""), &gap, Inconclusive, doubt);
}

/// Reference: Req: SCN-009, SCN-012, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn edge_order() {
    let r = record(&[("a", "L 10H 30L"), ("b", "H 20L 40H")]);
    let order = |list: &str| format!("edge_order: {{between: [0us, 50us], order: [{list}]}}");
    let (ar, af) = ("{signal: a, edge: rising}", "{signal: a, edge: falling}");
    let (bf, ba) = ("{signal: b, edge: falling}", "{signal: b, edge: any}");
    let good = "the edges came in this order";
    expect(&order(&format!("{ar}, {bf}, {af}")), &r, Pass, good);
    expect(&order(&format!("{ar}, {ba}, {af}, {ba}")), &r, Pass, good);
    // Edges of a kind that is not listed do not count.
    expect(&order(&format!("{ar}, {bf}")), &r, Pass, good);
    let wrong = "edge 1 is a rising at 10 us";
    expect(&order(&format!("{bf}, {ar}")), &r, Fail, wrong);
    let more = "edge 2 is b rising at 40 us, after the end of the order";
    let r2 = record(&[("b", "H 20L 40H")]);
    expect(&order(ba), &r2, Fail, more);
    expect(
        &order(&format!("{ba}, {ba}, {ba}")),
        &r2,
        Fail,
        "only 2 edges",
    );
    let tie = record(&[("a", "L 10H"), ("b", "H 10L")]);
    let same = "edge 2 is b falling at 10 us, at the same time as the edge before it";
    expect(&order(&format!("{ar}, {bf}")), &tie, Fail, same);
    let x = record(&[("a", "L 10H"), ("b", "X 20L")]);
    let doubt = "b: the level is unknown at 0 ps";
    expect(&order(&format!("{ar}, {bf}")), &x, Inconclusive, doubt);
}

#[test]
fn pulse_width() {
    let check = |interval: &str, tolerance: &str| {
        format!(
            "pulse_width: {{signal: a, between: {interval}, level: high, equals: 10us, \
             tolerance: {tolerance}}}"
        )
    };
    let r = record(&[("a", "L 10H 19L 30H 41L 50H")]);
    let good = "2 pulses of 9 us to 11 us";
    expect(&check("[0us, 45us]", "10%"), &r, Pass, good);
    expect(&check("[0us, 45us]", "1us"), &r, Pass, good);
    expect(&check("[0us, 45us]", "9.9999%"), &r, Fail, "9 us at 10 us");
    expect(&check("[20us, 45us]", "999ns"), &r, Fail, "11 us at 30 us");
    // The pulse from 50 us on is cut off. It fails once it is certainly too long.
    expect(&check("[0us, 61us]", "10%"), &r, Pass, good);
    expect(
        &check("[0us, 62us]", "10%"),
        &r,
        Fail,
        "at least 12 us at 50 us",
    );
    let none = "no whole pulse in the interval";
    expect(&check("[11us, 25us]", "10%"), &r, Inconclusive, none);
    let x = record(&[("a", "L 10H 20L 30X 40L")]);
    let doubt = "the level is unknown at 30 us";
    expect(&check("[0us, 45us]", "10%"), &x, Inconclusive, doubt);
    expect(
        &check("[0us, 30us]", "10%"),
        &x,
        Pass,
        "1 pulses of 10 us to 10 us",
    );
    let bad = record(&[("a", "L 10H 25L 30X")]);
    expect(&check("[0us, 45us]", "10%"), &bad, Fail, "15 us at 10 us");
}

/// Reference: Req: SCN-009, SCN-016, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn period() {
    let check = |interval: &str, tolerance: &str| {
        format!("period: {{signal: a, between: {interval}, equals: 10us, tolerance: {tolerance}}}")
    };
    let r = record(&[("a", "L 5H 9L 14H 20L 25H 28L")]);
    let good = "2 periods of 9 us to 11 us";
    expect(&check("[0us, 30us]", "10%"), &r, Pass, good);
    expect(&check("[0us, 30us]", "1us"), &r, Pass, good);
    expect(
        &check("[0us, 30us]", "0.999999us"),
        &r,
        Fail,
        "9 us at 5 us",
    );
    expect(&check("[10us, 30us]", "9%"), &r, Fail, "11 us at 14 us");
    // The signal stops after 25 us. 11 us of silence are allowed.
    expect(&check("[0us, 36us]", "10%"), &r, Pass, good);
    let silent = "no rising edge for 11.000001 us after 25 us";
    expect(&check("[0us, 36.000001us]", "10%"), &r, Fail, silent);
    let short = "no whole period in the interval";
    expect(&check("[6us, 15us]", "10%"), &r, Inconclusive, short);
    let x = record(&[("a", "L 5H 9L 15H 20X 25H")]);
    let doubt = "the level is unknown at 20 us";
    expect(&check("[0us, 30us]", "10%"), &x, Inconclusive, doubt);
    let early = until(30, &[("a", "L 5H 9L 15H 20L 25H 28L")]);
    let doubt = "the level is not observed at 30.000001 us";
    expect(&check("[0us, 32us]", "10%"), &early, Inconclusive, doubt);
}

#[test]
fn frequency() {
    let check = |interval: &str, tolerance: &str| {
        format!(
            "frequency: {{signal: a, between: {interval}, equals: 100kHz, \
             tolerance: {tolerance}}}"
        )
    };
    // Periods of 8 us and 12 us: the mean is 10 us.
    let r = record(&[("a", "L 5H 6L 13H 20L 25H 28L")]);
    expect(
        &check("[0us, 30us]", "0%"),
        &r,
        Pass,
        "100 kHz over 2 cycles",
    );
    // One cycle of 8 us is 125 kHz.
    expect(
        &check("[0us, 15us]", "25%"),
        &r,
        Pass,
        "125 kHz over 1 cycles",
    );
    expect(
        &check("[0us, 15us]", "25kHz"),
        &r,
        Pass,
        "125 kHz over 1 cycles",
    );
    expect(
        &check("[0us, 15us]", "24.9999%"),
        &r,
        Fail,
        "125 kHz over 1 cycles",
    );
    // One cycle of 12 us is 83.333 kHz, and 1/6 is 16.6667 %.
    let slow = "83.333333 kHz over 1 cycles";
    expect(&check("[10us, 30us]", "16.6667%"), &r, Pass, slow);
    expect(&check("[10us, 30us]", "16.6666%"), &r, Fail, slow);
    // Silence is allowed up to two of the longest periods, here 20 us.
    expect(
        &check("[0us, 45us]", "0%"),
        &r,
        Pass,
        "100 kHz over 2 cycles",
    );
    let silent = "no rising edge for 21 us after 25 us";
    expect(&check("[0us, 46us]", "0%"), &r, Fail, silent);
    let flat = record(&[("a", "L")]);
    let silent = "no rising edge for 90 us after 0 ps";
    expect(&check("[0us, 90us]", "1%"), &flat, Fail, silent);
    let none = "no whole cycle in the interval";
    expect(&check("[0us, 15us]", "1%"), &flat, Inconclusive, none);
    let z = record(&[("a", "L 5H 6L 15H 16L 20Z")]);
    let doubt = "the level is high-z at 20 us";
    expect(&check("[0us, 30us]", "1%"), &z, Inconclusive, doubt);
}

#[test]
fn duty() {
    let check = |interval: &str, tolerance: &str| {
        format!("duty: {{signal: a, between: {interval}, equals: 40%, tolerance: {tolerance}}}")
    };
    // High for 3 us and 5 us in two cycles of 10 us: 40 %. The first cycle alone is 30 %.
    let r = record(&[("a", "L 5H 8L 15H 20L 25H 28L")]);
    expect(&check("[0us, 30us]", "0%"), &r, Pass, "40 % over 2 cycles");
    expect(&check("[0us, 16us]", "10%"), &r, Pass, "30 % over 1 cycles");
    // The tolerance is in percentage points, not relative.
    expect(
        &check("[0us, 16us]", "9.9999%"),
        &r,
        Fail,
        "30 % over 1 cycles",
    );
    expect(
        &check("[10us, 26us]", "10%"),
        &r,
        Pass,
        "50 % over 1 cycles",
    );
    let none = "no whole cycle in the interval";
    expect(&check("[6us, 14us]", "1%"), &r, Inconclusive, none);
    let silent = "no rising edge for 22 us after 25 us";
    expect(&check("[0us, 47us]", "1%"), &r, Inconclusive, silent);
    expect(&check("[0us, 45us]", "1%"), &r, Pass, "40 % over 2 cycles");
    let gap = record(&[("a", "L 5H 8L 15? 20L 25H 28L")]);
    let doubt = "the level is not observed at 15 us";
    expect(&check("[0us, 30us]", "1%"), &gap, Inconclusive, doubt);
}

/// Reference: Req: SCN-010, SCN-015, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn response_after_a_time() {
    let check = |rest: &str| format!("response: {{after: {{time: 10us}}, signal: a, {rest}}}");
    let r = record(&[("a", "H 30L 40H 60L")]);
    let becomes = |within: &str| check(&format!("within: {within}, becomes: low"));
    // The deadline is included.
    expect(&becomes("20us"), &r, Pass, "20 us after 10 us");
    let late = "no response within 19.999999 us after 10 us";
    expect(&becomes("19.999999us"), &r, Fail, late);
    let high = check("within: 5us, becomes: high");
    expect(&high, &r, Pass, "0 ps after 10 us");
    let edge = check("within: 25us, edge: falling");
    expect(&edge, &r, Pass, "20 us after 10 us");
    let edge = check("within: 25us, edge: rising");
    expect(&edge, &r, Fail, "no response within 25 us after 10 us");

    // `stays_until` wants the level from the deadline on.
    let stays = |within: &str, until: &str| {
        check(&format!(
            "within: {within}, becomes: low, stays_until: {until}"
        ))
    };
    expect(&stays("25us", "40us"), &r, Pass, "20 us after 10 us");
    expect(&stays("25us", "41us"), &r, Fail, "high at 40 us");
    expect(&stays("30us", "80us"), &r, Fail, "high at 40 us");
    expect(&stays("55us", "80us"), &r, Pass, "50 us after 10 us");

    let early = check("within: 25us, not_before: 20us, becomes: low");
    expect(&early, &r, Pass, "20 us after 10 us");
    let early = check("within: 25us, not_before: 20.000001us, becomes: low");
    expect(&early, &r, Fail, "20 us after 10 us");

    let x = record(&[("a", "H 20X 50L")]);
    let doubt = "the level is unknown 10 us after 10 us";
    expect(&becomes("20us"), &x, Inconclusive, doubt);
    expect(&becomes("40us"), &x, Pass, "40 us after 10 us");
    let z = record(&[("a", "H 15Z")]);
    let floats = check("within: 5us, becomes: high-z");
    expect(&floats, &z, Pass, "5 us after 10 us");
    let short = until(20, &[("a", "H")]);
    let doubt = "the signal is not observed 10.000001 us after 10 us";
    expect(&becomes("20us"), &short, Inconclusive, doubt);
}

/// Reference: Req: SCN-010, SCN-012, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn response_after_every_edge() {
    let check = |interval: &str, rest: &str| {
        format!(
            "response: {{after: {{edge: {{signal: a, edge: rising, between: {interval}}}}}, \
             signal: b, {rest}}}"
        )
    };
    let r = record(&[("a", "L 10H 15L 40H 45L"), ("b", "L 12H 20L 43H 50L")]);
    let ok = "all 2 edges answered";
    let both = "[0us, 60us]";
    expect(&check(both, "within: 3us, edge: rising"), &r, Pass, ok);
    let late = "no response within 2 us after 40 us";
    expect(&check(both, "within: 2us, edge: rising"), &r, Fail, late);
    let early = check(both, "within: 5us, not_before: 3us, edge: rising");
    expect(&early, &r, Fail, "2 us after 10 us");
    let never = "the trigger edge never came";
    let quiet = check("[16us, 40us]", "within: 5us, edge: rising");
    expect(&quiet, &r, Inconclusive, never);
    let x = record(&[("a", "X 40H 45L"), ("b", "L 43H")]);
    let doubt = "a: the level is unknown at 0 ps";
    expect(
        &check(both, "within: 5us, edge: rising"),
        &x,
        Inconclusive,
        doubt,
    );
    // On one signal, the trigger does not answer itself.
    let own = "response: {after: {edge: {signal: a, edge: rising, between: [0us, 20us]}}, \
               signal: a, within: 5us, edge: rising}";
    expect(own, &r, Fail, "no response within 5 us after 10 us");
}

#[test]
fn never_together() {
    let check = "never_together: {signals: [a, b], level: high, between: [0us, 50us]}";
    let r = record(&[("a", "L 10H 20L 30H"), ("b", "H 10L 20H 30L")]);
    expect(check, &r, Pass, "never at once");
    let r = record(&[("a", "L 10H 21L"), ("b", "H 10L 20H")]);
    expect(check, &r, Fail, "a and b at 20 us");
    let r = record(&[("a", "L 10H 20L"), ("b", "L 15X 18L")]);
    let doubt = "a and b are high and unknown at 15 us";
    expect(check, &r, Inconclusive, doubt);
    // An unknown level does not matter while the other signal is low or floats.
    let r = record(&[("a", "L 10H 20L 40Z"), ("b", "L 25X 45L")]);
    expect(check, &r, Pass, "never at once");
}

fn frame(us: u64, id: u32, data: &[u8]) -> CanFrame {
    CanFrame {
        time: SimTime(us * US),
        id,
        extended: false,
        remote: false,
        fd: false,
        data: data.to_vec(),
        source: "dut.CAN_0".into(),
    }
}

#[test]
fn can_frames() {
    let mut r = record(&[]);
    let frames = vec![
        frame(10, 0x120, &[1, 0xF0]),
        frame(12, 0x121, &[]),
        frame(20, 0x120, &[1, 0xF1]),
        frame(31, 0x120, &[1, 0xF2]),
        frame(40, 0x120, &[2, 0xF2]),
    ];
    r.frames.insert("dut.CAN0".into(), frames);
    let check = |interval: &str, rest: &str| {
        format!("can_frames: {{network: dut.CAN0, id: 0x120, between: {interval}{rest}}}")
    };
    let all = "4 frames, 0 more with other data";
    expect(&check("[10us, 41us]", ", count: 4"), &r, Pass, all);
    expect(&check("[10us, 41us]", ""), &r, Pass, all);
    let three = "3 frames, 0 more with other data";
    expect(&check("[10us, 40us]", ", count: 4"), &r, Fail, three);
    expect(&check("[10us, 41us]", ", count: {max: 3}"), &r, Fail, all);
    let exact = check("[0us, 50us]", ", data: 01 f1, count: 1");
    expect(&exact, &r, Pass, "1 frames, 3 more with other data");
    let mask = check("[0us, 50us]", ", data: 01 f0, mask: ff f0, count: 3");
    expect(&mask, &r, Pass, "3 frames, 1 more with other data");
    let length = check("[0us, 50us]", ", data: \"01\"");
    expect(&length, &r, Fail, "0 frames, 4 more with other data");

    let period = |interval: &str, tolerance: &str| {
        check(interval, &format!(", period: 10us, tolerance: {tolerance}"))
    };
    expect(&period("[5us, 45us]", "10%"), &r, Pass, all);
    expect(&period("[5us, 45us]", "1us"), &r, Pass, all);
    let long = "11 us between frames at 20 us";
    expect(&period("[5us, 45us]", "9%"), &r, Fail, long);
    let silent = "no frame for 12 us after 40 us";
    expect(&period("[5us, 52us]", "10%"), &r, Fail, silent);
    let few = "1 frames, 0 more with other data, too few for a period";
    expect(&period("[15us, 25us]", "10%"), &r, Inconclusive, few);

    r.end = SimTime(45 * US);
    let ended = "4 frames, 0 more with other data, but the run ended at 45 us";
    expect(&check("[0us, 50us]", ", count: 4"), &r, Inconclusive, ended);
    expect(&check("[0us, 50us]", ", count: 3"), &r, Fail, all);
    let other = "can_frames: {network: can1, id: 1, between: [0us, 1us]}";
    expect(other, &r, Inconclusive, "the network was not observed");
}

/// Reference: Req: SCN-017, DATA-010, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn evidence_names_the_deciding_edges() {
    let r = record(&[("a", "L 10H 20L 35H")]);
    let o = outcome(
        "period: {signal: a, between: [0us, 40us], equals: 10us, tolerance: 1%}",
        &r,
    );
    assert_eq!(o.verdict, Fail);
    assert_eq!(
        o.expected,
        "every period of a in [0 ps, 40 us) is 10 us ± 1 %"
    );
    let seen: Vec<_> = o
        .evidence
        .iter()
        .map(|e| (e.time_ps.as_str(), e.seq.as_deref(), e.value.as_str()))
        .collect();
    let want = [
        ("10000000", Some("0"), "high"),
        ("35000000", Some("2"), "high"),
    ];
    assert_eq!(seen, want);
    let o = outcome("level_at: {signal: a, at: 5us, equals: low}", &r);
    assert_eq!(
        (o.evidence[0].seq.as_ref(), o.evidence[0].value.as_str()),
        (None, "low")
    );
}
