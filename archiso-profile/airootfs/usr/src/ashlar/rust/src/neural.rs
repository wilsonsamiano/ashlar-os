//! Runs the two small neural networks that find and compare faces, from their ONNX files. It knows only what those
//! need, and says so when a file asks for anything else.

use std::arch::x86_64::{__m128, _mm_add_ps, _mm_loadu_ps, _mm_mul_ps, _mm_set1_ps, _mm_storeu_ps};
use std::collections::HashMap;

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tensor {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
}

impl Tensor {
    pub fn new(shape: &[usize], data: Vec<f32>) -> Tensor {
        Tensor { shape: shape.to_vec(), data }
    }

    /// Channels, height and width of one picture
    fn picture(&self) -> Result<[usize; 3]> {
        match self.shape[..] {
            [1, channels, height, width] if self.data.len() == channels * height * width => Ok([channels, height, width]),
            _ => Err(format!("{:?} is not one picture", self.shape)),
        }
    }
}

// ---- The file: protocol buffers -------------------------------------------------------------------------------------

enum Field<'a> {
    Number(u64),
    Float(f32),
    Bytes(&'a [u8]),
}

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn number(&mut self) -> Option<u64> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first()?;
            self.0 = rest;
            number |= u64::from(byte & 127) << shift;
            if byte < 128 {
                return Some(number);
            }
        }
        None
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u64, Field<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let key = self.number()?;
        let field = match key & 7 {
            0 => Field::Number(self.number()?),
            1 => Field::Bytes(self.take(8)?),
            2 => {
                let length = usize::try_from(self.number()?).ok()?;
                Field::Bytes(self.take(length)?)
            }
            5 => Field::Float(f32::from_le_bytes(self.take(4)?.try_into().ok()?)),
            _ => return None,
        };
        Some((key >> 3, field))
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks().0.iter().map(|four| f32::from_le_bytes(*four)).collect()
}

/// A tensor of the file and its name. One that holds no decimal numbers stays empty.
fn stored(bytes: &[u8]) -> Result<(String, Tensor)> {
    let (mut name, mut kind, mut tensor) = (String::new(), 0, Tensor::default());
    for field in Fields(bytes) {
        match field {
            (1, Field::Number(size)) => tensor.shape.push(size as usize),
            (1, Field::Bytes(sizes)) => {
                let mut sizes = Fields(sizes);
                tensor.shape.extend(std::iter::from_fn(|| sizes.number()).map(|size| size as usize));
            }
            (2, Field::Number(number)) => kind = number,
            (4 | 9, Field::Bytes(numbers)) => tensor.data = floats(numbers),
            (4, Field::Float(number)) => tensor.data.push(number),
            (8, Field::Bytes(bytes)) => name = text(bytes),
            _ => {}
        }
    }
    if kind != 1 {
        tensor.data.clear();
    } else if tensor.shape.iter().try_fold(1usize, |all, size| all.checked_mul(*size)) != Some(tensor.data.len()) {
        return Err(format!("the numbers of {name} are damaged"));
    }
    Ok((name, tensor))
}

#[derive(Default)]
struct Step {
    does: String,
    from: Vec<String>,
    to: String,
    /// Settings that are whole numbers, and those that are not
    whole: HashMap<String, Vec<usize>>,
    decimal: HashMap<String, f32>,
}

impl Step {
    fn read(bytes: &[u8]) -> Step {
        let mut step = Step::default();
        for field in Fields(bytes) {
            match field {
                (1, Field::Bytes(name)) => step.from.push(text(name)),
                (2, Field::Bytes(name)) if step.to.is_empty() => step.to = text(name),
                (4, Field::Bytes(name)) => step.does = text(name),
                (5, Field::Bytes(setting)) => {
                    let (mut name, mut whole) = (String::new(), Vec::new());
                    for field in Fields(setting) {
                        match field {
                            (1, Field::Bytes(bytes)) => name = text(bytes),
                            (2, Field::Float(number)) => drop(step.decimal.insert(name.clone(), number)),
                            (3 | 8, Field::Number(number)) => whole.push(number as usize),
                            (8, Field::Bytes(numbers)) => {
                                let mut numbers = Fields(numbers);
                                whole.extend(std::iter::from_fn(|| numbers.number()).map(|number| number as usize));
                            }
                            _ => {}
                        }
                    }
                    step.whole.insert(name, whole);
                }
                _ => {}
            }
        }
        step
    }

    /// A setting that must be the same in every direction
    fn even(&self, name: &str, otherwise: usize) -> Result<usize> {
        match self.whole.get(name).map(Vec::as_slice) {
            None | Some([]) => Ok(otherwise),
            Some([first, rest @ ..]) if rest.iter().all(|number| number == first) => Ok(*first),
            Some(other) => Err(format!("{name} {other:?} is not supported")),
        }
    }
}

// ---- The arithmetic -------------------------------------------------------------------------------------------------

/// Columns that are worked on at once: two registers of the processor
const WIDE: usize = 8;
/// Rows of the right side that fit into its nearest memory together with the result
const DEEP: usize = 256;
/// From this many multiplications on, more threads are worth their start.
const MANY: usize = 1 << 20;
/// As many as the processor has cores. Its other two threads share those, and gain nothing.
const THREADS: usize = 2;

/// Eight numbers, as the two registers that hold them
type Lane = [__m128; 2];

#[inline(always)]
fn lane(numbers: &[f32; WIDE]) -> Lane {
    // SAFETY: there are eight numbers to read, and they may start anywhere.
    unsafe { [_mm_loadu_ps(numbers.as_ptr()), _mm_loadu_ps(numbers.as_ptr().add(4))] }
}

#[inline(always)]
fn put(numbers: &mut [f32; WIDE], [first, second]: Lane) {
    // SAFETY: there is room for eight numbers, and they may start anywhere.
    unsafe {
        _mm_storeu_ps(numbers.as_mut_ptr(), first);
        _mm_storeu_ps(numbers.as_mut_ptr().add(4), second);
    }
}

#[inline(always)]
fn add(sum: &mut Lane, factor: f32, numbers: Lane) {
    // SAFETY: every 64-bit processor from Intel or AMD can do this.
    unsafe {
        let factor = _mm_set1_ps(factor);
        sum[0] = _mm_add_ps(sum[0], _mm_mul_ps(factor, numbers[0]));
        sum[1] = _mm_add_ps(sum[1], _mm_mul_ps(factor, numbers[1]));
    }
}

/// Adds `left` times `right` to four rows of the result. Written out, as the compiler would not do it by itself.
fn kernel(left: [&[f32]; 4], right: &[Lane], sums: &mut [[f32; WIDE]; 4]) {
    let [mut a, mut b, mut c, mut d] = [lane(&sums[0]), lane(&sums[1]), lane(&sums[2]), lane(&sums[3])];
    let factors = left[0].iter().zip(left[1]).zip(left[2].iter().zip(left[3]));
    for (numbers, ((one, two), (three, four))) in right.iter().zip(factors) {
        add(&mut a, *one, *numbers);
        add(&mut b, *two, *numbers);
        add(&mut c, *three, *numbers);
        add(&mut d, *four, *numbers);
    }
    let [one, two, three, four] = sums;
    put(one, a);
    put(two, b);
    put(three, c);
    put(four, d);
}

/// `out` += `left` * `right`. All are stored row by row; `right` has `deep` rows of `columns`.
fn multiply(left: &[f32], right: &[f32], deep: usize, columns: usize, out: &mut [f32]) {
    let rows = left.len() / deep;
    let mut packed = [lane(&[0.0; WIDE]); DEEP];
    for first in (0..deep).step_by(DEEP) {
        let packed = &mut packed[..DEEP.min(deep - first)];
        for at in (0..columns).step_by(WIDE) {
            let wide = WIDE.min(columns - at);
            for (row, packed) in packed.iter_mut().enumerate() {
                let mut numbers = [0.0; WIDE];
                numbers[..wide].copy_from_slice(&right[(first + row) * columns + at..][..wide]);
                *packed = lane(&numbers);
            }
            for top in (0..rows).step_by(4) {
                // Below the last row, that one is worked out again, and not used.
                let factors = [0, 1, 2, 3].map(|row| &left[(top + row).min(rows - 1) * deep + first..][..packed.len()]);
                let mut sums = [[0.0; WIDE]; 4];
                let places = (top..rows.min(top + 4)).map(|row| row * columns + at);
                for (sum, place) in sums.iter_mut().zip(places.clone()) {
                    sum[..wide].copy_from_slice(&out[place..][..wide]);
                }
                kernel(factors, packed, &mut sums);
                for (sum, place) in sums.iter().zip(places) {
                    out[place..][..wide].copy_from_slice(&sum[..wide]);
                }
            }
        }
    }
}

/// Shares work on many rows out to the processor's cores: each gets its part of `left`, and of `out` to add to.
fn share(left: &[f32], deep: usize, out: &mut [f32], columns: usize, work: impl Fn(usize, &[f32], &mut [f32]) + Sync) {
    let rows = left.len() / deep;
    if left.len() * columns < MANY {
        return work(0, left, out);
    }
    let each = rows.div_ceil(THREADS).next_multiple_of(4);
    std::thread::scope(|scope| {
        let mut parts = left.chunks(each * deep).zip(out.chunks_mut(each * columns)).enumerate();
        let here = parts.next();
        for (at, (left, out)) in parts {
            let work = &work;
            scope.spawn(move || work(at * each, left, out));
        }
        if let Some((_, (left, out))) = here {
            work(0, left, out);
        }
    });
}

fn multiply_together(left: &[f32], right: &[f32], deep: usize, columns: usize, out: &mut [f32]) {
    share(left, deep, out, columns, |_, left, out| multiply(left, right, deep, columns, out));
}

/// How a window moves over a picture: its size, how far it goes each time, and the empty border
struct Window {
    size: usize,
    stride: usize,
    border: usize,
}

impl Window {
    fn stops(&self, length: usize) -> Result<usize> {
        let room = (length + 2 * self.border).checked_sub(self.size).ok_or("the picture is too small")?;
        Ok(room / self.stride.max(1) + 1)
    }

    /// What one place in the window sees at each stop, for one channel
    fn sees(&self, channel: &[f32], [height, width]: [usize; 2], [down, right]: [usize; 2], out: &mut [f32], across: usize) {
        // The stops that are not in the border on the left or right
        let first = self.border.saturating_sub(right).div_ceil(self.stride).min(across);
        let after = (width + self.border).saturating_sub(right).div_ceil(self.stride).clamp(first, across);
        for (stop, row) in out.chunks_mut(across).enumerate() {
            let Some(y) = (stop * self.stride + down).checked_sub(self.border).filter(|y| *y < height) else {
                row.fill(0.0);
                continue;
            };
            row[..first].fill(0.0);
            row[after..].fill(0.0);
            let (row, start) = (&mut row[first..after], first * self.stride + right - self.border);
            let from = &channel[y * width..][..width];
            if self.stride == 1 {
                row.copy_from_slice(&from[start..][..row.len()]);
            } else {
                row.iter_mut().zip(from[start..].iter().step_by(self.stride)).for_each(|(out, from)| *out = *from);
            }
        }
    }
}

impl Window {
    /// Adds what the window gives at each stop on one channel to `out`.
    fn one_channel(&self, channel: &[f32], [height, width]: [usize; 2], weights: &[f32], out: &mut [f32], across: usize, bordered: &mut Vec<f32>) {
        // With its border around it, no place in the window needs a look at whether it is inside. The numbers after the
        // last row let every row be read in whole lanes.
        let wide = width + 2 * self.border;
        bordered.clear();
        bordered.resize(wide * (height + 2 * self.border) + 2 * WIDE, 0.0);
        for (row, from) in channel.chunks(width).enumerate() {
            bordered[(row + self.border) * wide + self.border..][..width].copy_from_slice(from);
        }
        for (stop, out) in out.chunks_mut(across).enumerate() {
            let from = &bordered[stop * self.stride * wide..];
            let places = weights.iter().enumerate().map(|(place, weight)| (place / self.size * wide + place % self.size, *weight));
            if self.stride == 1 {
                // Four registers at once, as each has to wait for its last sum
                let rows: Vec<_> = places.map(|(place, weight)| (from[place..][..across.next_multiple_of(2 * WIDE)].as_chunks().0, weight)).collect();
                for (at, out) in out.chunks_mut(2 * WIDE).enumerate() {
                    let mut numbers = [[0.0; WIDE]; 2];
                    numbers.as_flattened_mut()[..out.len()].copy_from_slice(out);
                    let [mut left, mut right] = [lane(&numbers[0]), lane(&numbers[1])];
                    for (row, weight) in &rows {
                        add(&mut left, *weight, lane(&row[at * 2]));
                        add(&mut right, *weight, lane(&row[at * 2 + 1]));
                    }
                    put(&mut numbers[0], left);
                    put(&mut numbers[1], right);
                    out.copy_from_slice(&numbers.as_flattened()[..out.len()]);
                }
            } else {
                for (at, out) in out.iter_mut().enumerate() {
                    *out += places.clone().map(|(place, weight)| from[at * self.stride + place] * weight).sum::<f32>();
                }
            }
        }
    }
}

fn convolve(input: &Tensor, weights: &Tensor, bias: Option<&Tensor>, groups: usize, window: &Window) -> Result<Tensor> {
    let [channels, height, width] = input.picture()?;
    let size = window.size;
    let made = *weights.shape.first().ok_or("a layer has no weights")?;
    let (down, across) = (window.stops(height)?, window.stops(width)?);
    let columns = down * across;
    let mut out = match bias {
        Some(bias) if bias.data.len() == made => bias.data.iter().flat_map(|bias| std::iter::repeat_n(*bias, columns)).collect(),
        Some(_) => return Err("a layer has the wrong size".into()),
        None => vec![0.0; made * columns],
    };
    if weights.shape != [made, channels / groups.max(1), size, size] {
        return Err("a layer does not fit the one before it".into());
    }
    if groups == 1 && size == 1 && window.stride == 1 && window.border == 0 {
        multiply_together(&weights.data, &input.data, channels, columns, &mut out);
    } else if groups == 1 {
        let mut seen = vec![0.0; channels * size * size * columns];
        for (at, out) in seen.chunks_mut(columns).enumerate() {
            let (channel, place) = (at / (size * size), at % (size * size));
            let channel = &input.data[channel * height * width..][..height * width];
            window.sees(channel, [height, width], [place / size, place % size], out, across);
        }
        multiply_together(&weights.data, &seen, channels * size * size, columns, &mut out);
    } else if groups == channels && made == channels {
        share(&weights.data, size * size, &mut out, columns, |first, weights, out| {
            let mut bordered = Vec::new();
            let channels = input.data.chunks(height * width).skip(first).zip(weights.chunks(size * size));
            for ((channel, weights), out) in channels.zip(out.chunks_mut(columns)) {
                window.one_channel(channel, [height, width], weights, out, across, &mut bordered);
            }
        });
    } else {
        return Err(format!("{groups} groups are not supported"));
    }
    Ok(Tensor::new(&[1, made, down, across], out))
}

fn largest(input: &Tensor, window: &Window) -> Result<Tensor> {
    let [channels, height, width] = input.picture()?;
    if window.border != 0 {
        return Err("a border is not supported here".into());
    }
    let (down, across) = (window.stops(height)?, window.stops(width)?);
    let mut out = vec![f32::MIN; channels * down * across];
    let mut seen = vec![0.0; down * across];
    for (channel, out) in input.data.chunks(height * width).zip(out.chunks_mut(down * across)) {
        for place in 0..window.size * window.size {
            window.sees(channel, [height, width], [place / window.size, place % window.size], &mut seen, across);
            out.iter_mut().zip(&seen).for_each(|(out, seen)| *out = out.max(*seen));
        }
    }
    Ok(Tensor::new(&[1, channels, down, across], out))
}

/// Twice as wide and high, with every point repeated
fn doubled(input: &Tensor) -> Result<Tensor> {
    let [channels, height, width] = input.picture()?;
    let mut out = Vec::with_capacity(input.data.len() * 4);
    for row in input.data.chunks(width) {
        for _ in 0..2 {
            out.extend(row.iter().flat_map(|point| [*point; 2]));
        }
    }
    Ok(Tensor::new(&[1, channels, height * 2, width * 2], out))
}

/// Changes each channel in its own way.
fn each_channel(mut tensor: Tensor, change: impl Fn(usize, &mut [f32])) -> Result<Tensor> {
    let channels = *tensor.shape.get(1).filter(|channels| **channels > 0).ok_or("a layer has no channels")?;
    let size = tensor.data.len() / channels;
    tensor.data.chunks_mut(size.max(1)).enumerate().for_each(|(channel, points)| change(channel, points));
    Ok(tensor)
}

// ---- The network ----------------------------------------------------------------------------------------------------

pub struct Network {
    steps: Vec<Step>,
    stored: HashMap<String, Tensor>,
}

impl Network {
    pub fn read(file: &[u8]) -> Result<Network> {
        let graph = Fields(file).find_map(|field| match field {
            (7, Field::Bytes(graph)) => Some(graph),
            _ => None,
        });
        let mut network = Network { steps: Vec::new(), stored: HashMap::new() };
        for field in Fields(graph.ok_or("this is not an ONNX file")?) {
            match field {
                (1, Field::Bytes(step)) => network.steps.push(Step::read(step)),
                (5, Field::Bytes(tensor)) => {
                    let (name, tensor) = stored(tensor)?;
                    network.stored.insert(name, tensor);
                }
                _ => {}
            }
        }
        if network.steps.is_empty() { Err("the network is empty".into()) } else { Ok(network) }
    }

    /// Everything it works out from `input` that no later step uses, by name
    pub fn run(&self, input: Tensor) -> Result<HashMap<String, Tensor>> {
        // How often each result is still needed
        let mut needed: HashMap<&str, usize> = HashMap::new();
        for name in self.steps.iter().flat_map(|step| &step.from) {
            *needed.entry(name).or_default() += 1;
        }
        let first = self.steps.first().and_then(|step| step.from.first()).ok_or("the network is empty")?;
        let mut known = HashMap::from([(first.clone(), input)]);
        for step in &self.steps {
            let from = step.from.first().ok_or("a step has no input")?;
            let left = needed.get_mut(from.as_str()).map_or(0, |count| { *count -= 1; *count });
            let input = if left == 0 { known.remove(from) } else { known.get(from).cloned() };
            let input = input.ok_or_else(|| format!("{from} is missing"))?;
            let done = self.step(step, input, &known).map_err(|error| format!("{} {}: {error}", step.does, step.to))?;
            known.insert(step.to.clone(), done);
        }
        known.retain(|name, _| !needed.contains_key(name.as_str()));
        Ok(known)
    }

    fn step(&self, step: &Step, mut input: Tensor, known: &HashMap<String, Tensor>) -> Result<Tensor> {
        let other = |at: usize| step.from.get(at).and_then(|name| self.stored.get(name).or_else(|| known.get(name)));
        let need = |at: usize| other(at).ok_or("a part is missing");
        let window = || -> Result<Window> {
            if step.even("dilations", 1)? != 1 || step.even("ceil_mode", 0)? != 0 {
                return Err("its window is not supported".into());
            }
            Ok(Window { size: step.even("kernel_shape", 1)?, stride: step.even("strides", 1)?, border: step.even("pads", 0)? })
        };
        match step.does.as_str() {
            "Conv" => convolve(&input, need(1)?, other(2), step.even("group", 1)?, &window()?),
            "MaxPool" => largest(&input, &window()?),
            "Resize" if need(2)?.data == [1.0, 1.0, 2.0, 2.0] => doubled(&input),
            "Relu" => {
                input.data.iter_mut().for_each(|point| *point = point.max(0.0));
                Ok(input)
            }
            "PRelu" => {
                let slopes = &need(1)?.data;
                if input.shape.get(1) != Some(&slopes.len()) {
                    return Err("it does not fit the layer before it".into());
                }
                each_channel(input, |channel, points| {
                    points.iter_mut().for_each(|point| *point = point.max(0.0) + slopes[channel] * point.min(0.0));
                })
            }
            "BatchNormalization" => {
                let [scale, shift, mean, spread] = [&need(1)?.data, &need(2)?.data, &need(3)?.data, &need(4)?.data];
                if [scale, shift, mean, spread].iter().any(|part| input.shape.get(1) != Some(&part.len())) {
                    return Err("it does not fit the layer before it".into());
                }
                let least = step.decimal.get("epsilon").copied().unwrap_or(1e-5);
                each_channel(input, |channel, points| {
                    let factor = scale[channel] / (spread[channel] + least).sqrt();
                    let add = shift[channel] - mean[channel] * factor;
                    points.iter_mut().for_each(|point| *point = *point * factor + add);
                })
            }
            "Sub" | "Mul" => {
                let [number] = need(1)?.data[..] else { return Err("only one number is supported".into()) };
                let subtract = step.does == "Sub";
                input.data.iter_mut().for_each(|point| *point = if subtract { *point - number } else { *point * number });
                Ok(input)
            }
            "Add" => {
                let more = need(1)?;
                if more.shape != input.shape {
                    return Err("both sides must have the same size".into());
                }
                input.data.iter_mut().zip(&more.data).for_each(|(point, more)| *point += more);
                Ok(input)
            }
            "Sigmoid" => {
                input.data.iter_mut().for_each(|point| *point = 1.0 / (1.0 + (-*point).exp()));
                Ok(input)
            }
            // From channel by channel to point by point. The Reshape after it only makes one list of them.
            "Transpose" if step.whole.get("perm").is_some_and(|order| order == &[0, 2, 3, 1]) => {
                let [channels, height, width] = input.picture()?;
                let size = height * width;
                let data = (0..size).flat_map(|point| (0..channels).map(move |channel| channel * size + point));
                Ok(Tensor::new(&[1, size, channels], data.map(|at| input.data[at]).collect()))
            }
            "Reshape" if input.shape.len() == 3 => Ok(input),
            "Dropout" => Ok(input),
            "Flatten" => Ok(Tensor::new(&[1, input.data.len()], input.data)),
            "Gemm" => {
                let (weights, bias) = (need(1)?, need(2)?);
                let plain = step.even("transB", 0)? == 1 && step.even("transA", 0)? == 0
                    && ["alpha", "beta"].iter().all(|name| step.decimal.get(*name).is_none_or(|factor| *factor == 1.0));
                if !plain || weights.shape != [bias.data.len(), input.data.len()] {
                    return Err("it does not fit the layer before it".into());
                }
                let mut out = bias.data.clone();
                multiply_together(&weights.data, &input.data, input.data.len(), 1, &mut out);
                Ok(Tensor::new(&[1, out.len()], out))
            }
            _ => Err("this step is not supported".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(count: usize) -> Vec<f32> {
        (0..count).map(|number| ((number * 37 + 11) % 101) as f32 / 10.0 - 5.0).collect()
    }

    /// The same as `convolve`, straight from the definition
    fn slowly(input: &Tensor, weights: &Tensor, bias: &[f32], groups: usize, window: &Window) -> Vec<f32> {
        let [channels, height, width] = input.picture().unwrap();
        let (down, across, each) = (window.stops(height).unwrap(), window.stops(width).unwrap(), channels / groups);
        let mut out = Vec::new();
        for made in 0..weights.shape[0] {
            for stop in 0..down * across {
                let mut sum = bias[made];
                for (at, weight) in weights.data[made * each * window.size.pow(2)..][..each * window.size.pow(2)].iter().enumerate() {
                    let (channel, place) = (at / window.size.pow(2) + made / (weights.shape[0] / groups) * each, at % window.size.pow(2));
                    let y = (stop / across * window.stride + place / window.size).wrapping_sub(window.border);
                    let x = (stop % across * window.stride + place % window.size).wrapping_sub(window.border);
                    if y < height && x < width {
                        sum += weight * input.data[(channel * height + y) * width + x];
                    }
                }
                out.push(sum);
            }
        }
        out
    }

    #[test]
    fn convolutions_are_right() {
        for (channels, made, groups, size, stride, border) in
            [(3, 7, 1, 3, 2, 1), (300, 6, 1, 1, 1, 0), (5, 5, 5, 3, 1, 1), (4, 4, 4, 3, 2, 1), (70, 129, 1, 1, 1, 0), (1, 1, 1, 3, 1, 1)]
        {
            let window = Window { size, stride, border };
            let input = Tensor::new(&[1, channels, 11, 13], numbers(channels * 143));
            let weights = Tensor::new(&[made, channels / groups, size, size], numbers(made * channels / groups * size * size));
            let bias = Tensor::new(&[made], numbers(made));
            let done = convolve(&input, &weights, Some(&bias), groups, &window).unwrap();
            let right = slowly(&input, &weights, &bias.data, groups, &window);
            assert_eq!(done.data.len(), right.len());
            for (one, other) in done.data.iter().zip(&right) {
                assert!((one - other).abs() < 0.02, "{one} {other} with {channels} {made} {groups} {size} {stride}");
            }
        }
    }

    #[test]
    fn small_steps_are_right() {
        let input = Tensor::new(&[1, 1, 2, 4], vec![1.0, 5.0, 2.0, 0.0, 3.0, 4.0, 9.0, -1.0]);
        let window = Window { size: 2, stride: 2, border: 0 };
        assert_eq!(largest(&input, &window).unwrap(), Tensor::new(&[1, 1, 1, 2], vec![5.0, 9.0]));
        assert_eq!(doubled(&Tensor::new(&[1, 1, 1, 2], vec![1.0, 2.0])).unwrap().data, [1.0, 1.0, 2.0, 2.0, 1.0, 1.0, 2.0, 2.0]);
    }

    #[test]
    fn damaged_files_are_refused() {
        for file in [&b""[..], b"\x3a", b"\x3a\x05abc", b"\x3a\x00", b"<html>", &[255; 40]] {
            assert!(Network::read(file).is_err(), "{file:?}");
        }
    }
}
