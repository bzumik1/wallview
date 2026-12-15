const _: &str = "WallView adapted TensorFlow Lite and gemmlowp quantization and rounding for its Rust interpreter. See agent/notices/VOICE.md.";

use std::collections::HashMap;

use super::flatbuffer::{error, Error, Table};

const CONCATENATION: i32 = 2;
const CONV_2D: i32 = 3;
const DEPTHWISE_CONV_2D: i32 = 4;
const FULLY_CONNECTED: i32 = 9;
const LOGISTIC: i32 = 14;
const RESHAPE: i32 = 22;
const STRIDED_SLICE: i32 = 45;
const SPLIT_V: i32 = 102;
const QUANTIZE: i32 = 114;
const CALL_ONCE: i32 = 129;
const VAR_HANDLE: i32 = 142;
const READ_VARIABLE: i32 = 143;
const ASSIGN_VARIABLE: i32 = 144;

const INT32: u8 = 2;
const UINT8: u8 = 3;
const INT8: u8 = 9;
const RESOURCE: u8 = 13;

const PADDING_SAME: u8 = 0;
const PADDING_VALID: u8 = 1;
const ACTIVATION_NONE: u8 = 0;
const ACTIVATION_RELU: u8 = 1;

const MAX_TENSOR_ELEMENTS: usize = 1 << 20;
const MAX_TENSORS: usize = 4096;
const MAX_OPERATORS: usize = 512;
const MAX_RANK: usize = 6;
const MAX_QUANTIZATION_PARAMETERS: usize = 1 << 16;
const MAX_NAME_BYTES: usize = 256;
const MAX_MEMORY_BYTES: usize = 1 << 20;
const MAX_WORK_PER_INVOKE: usize = 2_000_000;

pub fn quantize_multiplier(value: f64) -> (i32, i32) {
    if value <= 0.0 || !value.is_finite() {
        return (0, 0);
    }
    let bits = value.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    if biased == 0 {
        return (0, 0);
    }
    let mut shift = biased - 1022;
    let fraction = f64::from_bits((bits & !(0x7ffu64 << 52)) | (1022u64 << 52));
    let mut fixed = (fraction * (1u64 << 31) as f64).round() as i64;
    if fixed == 1i64 << 31 {
        fixed /= 2;
        shift += 1;
    }
    if shift < -31 {
        return (0, 0);
    }
    if shift > 30 {
        return (i32::MAX, 30);
    }
    (fixed as i32, shift)
}

fn saturating_rounding_doubling_high_multiply(a: i32, b: i32) -> i32 {
    if a == i32::MIN && b == i32::MIN {
        return i32::MAX;
    }
    let product = i64::from(a) * i64::from(b);
    let nudge = if product >= 0 { 1i64 << 30 } else { 1 - (1i64 << 30) };
    ((product + nudge) / (1i64 << 31)) as i32
}

fn rounding_divide_by_power_of_two(value: i32, exponent: i32) -> i32 {
    if exponent <= 0 {
        return value;
    }
    let mask = (1i64 << exponent) - 1;
    let remainder = i64::from(value) & mask;
    let threshold = (mask >> 1) + i64::from(value < 0);
    (value >> exponent) + i32::from(remainder > threshold)
}

pub fn multiply_by_quantized_multiplier(value: i32, multiplier: i32, shift: i32) -> i32 {
    let left = shift.max(0);
    let right = (-shift).max(0);
    rounding_divide_by_power_of_two(saturating_rounding_doubling_high_multiply(value.wrapping_mul(1 << left), multiplier), right)
}

#[derive(Clone, Default, Debug)]
struct Quantization {
    scales: Vec<f32>,
    zero_points: Vec<i64>,
}

impl Quantization {
    fn scale(&self) -> Result<f32, Error> {
        match self.scales.first() {
            Some(&scale) if scale > 0.0 && scale.is_finite() => Ok(scale),
            _ => error("tensor without a usable scale"),
        }
    }

    fn zero_point(&self) -> Result<i32, Error> {
        match self.zero_points.first().copied().unwrap_or(0) {
            point if (-128..=255).contains(&point) => Ok(point as i32),
            point => error(format!("zero point {point} out of range")),
        }
    }

    fn same_as(&self, other: &Quantization) -> bool {
        self.scales.first() == other.scales.first() && self.zero_points.first().copied().unwrap_or(0) == other.zero_points.first().copied().unwrap_or(0)
    }
}

struct TensorInfo<'a> {
    shape: Vec<usize>,
    kind: u8,
    constant: &'a [u8],
    quantization: Quantization,
}

impl TensorInfo<'_> {
    fn elements(&self) -> usize {
        self.shape.iter().product()
    }

    fn int8(&self) -> Result<Vec<i8>, Error> {
        if self.kind != INT8 || self.constant.len() != self.elements() {
            return error("expected a constant int8 tensor");
        }
        Ok(self.constant.iter().map(|&byte| byte as i8).collect())
    }

    fn int32(&self) -> Result<Vec<i32>, Error> {
        if self.kind != INT32 || self.constant.len() != 4 * self.elements() {
            return error("expected a constant int32 tensor");
        }
        Ok(self.constant.as_chunks::<4>().0.iter().map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Tensor(usize),
    Variable(usize),
}

struct Convolution {
    input: usize,
    output: usize,
    filter: Vec<i8>,
    bias: Vec<i32>,
    input_height: usize,
    input_width: usize,
    input_channels: usize,
    output_height: usize,
    output_width: usize,
    output_channels: usize,
    filter_height: usize,
    filter_width: usize,
    stride_height: usize,
    stride_width: usize,
    dilation_height: usize,
    dilation_width: usize,
    pad_height: usize,
    pad_width: usize,
    depth_multiplier: usize,
    depthwise: bool,
    input_offset: i32,
    output_offset: i32,
    multipliers: Vec<(i32, i32)>,
    minimum: i32,
    maximum: i32,
}

struct Dense {
    input: usize,
    output: usize,
    weights: Vec<i8>,
    bias: Vec<i32>,
    depth: usize,
    units: usize,
    batches: usize,
    input_offset: i32,
    weight_offset: i32,
    output_offset: i32,
    multipliers: Vec<(i32, i32)>,
    minimum: i32,
    maximum: i32,
}

enum Step {
    Copy { from: Slot, to: Slot },
    Concatenate { inputs: Vec<(usize, usize)>, output: usize, outer: usize },
    Gather { input: usize, output: usize, indices: Vec<u32> },
    Split { input: usize, outputs: Vec<(usize, usize)>, outer: usize },
    Convolve(Box<Convolution>),
    Dense(Box<Dense>),
    Lookup { input: usize, output: usize, table: Box<[u8; 256]> },
}

pub struct Model {
    steps: Vec<Step>,
    tensors: Vec<Vec<i8>>,
    variables: Vec<Vec<i8>>,
    initial: Vec<Vec<i8>>,
    input: usize,
    output: usize,
    pub stride: usize,
    pub features: usize,
}

impl Step {
    fn aliased(&self) -> bool {
        match self {
            Step::Copy { from: Slot::Tensor(from), to: Slot::Tensor(to) } => from == to,
            Step::Copy { .. } => false,
            Step::Concatenate { inputs, output, .. } => inputs.iter().any(|&(input, _)| input == *output),
            Step::Gather { input, output, .. } | Step::Lookup { input, output, .. } => input == output,
            Step::Split { input, outputs, .. } => outputs.iter().any(|&(output, _)| output == *input),
            Step::Convolve(convolution) => convolution.input == convolution.output,
            Step::Dense(dense) => dense.input == dense.output,
        }
    }

    fn footprint(&self) -> usize {
        match self {
            Step::Copy { .. } => 0,
            Step::Concatenate { inputs, .. } => inputs.len() * 16,
            Step::Gather { indices, .. } => indices.len() * 4,
            Step::Split { outputs, .. } => outputs.len() * 16,
            Step::Convolve(convolution) => convolution.filter.len() + convolution.bias.len() * 4 + convolution.multipliers.len() * 8,
            Step::Dense(dense) => dense.weights.len() + dense.bias.len() * 4 + dense.multipliers.len() * 8,
            Step::Lookup { .. } => 256,
        }
    }
}

fn product(values: &[usize]) -> usize {
    values.iter().fold(1usize, |total, &value| total.saturating_mul(value))
}

fn activation_range(activation: u8, output: &Quantization) -> Result<(i32, i32), Error> {
    match activation {
        ACTIVATION_NONE => Ok((-128, 127)),
        ACTIVATION_RELU => Ok((output.zero_point()?.clamp(-128, 127), 127)),
        other => error(format!("activation {other} is not supported")),
    }
}

fn zero_points_fit(kind: u8, quantization: &Quantization) -> bool {
    let range = match kind {
        INT8 => -128..=127,
        UINT8 => 0..=255,
        _ => return true,
    };
    quantization.zero_points.iter().all(|point| range.contains(point))
}

fn usable_scales(scales: &[f32], count: usize) -> Result<(), Error> {
    if scales.len() != 1 && scales.len() != count {
        return error("weight scales do not match the channels");
    }
    if scales.iter().any(|&scale| !(scale.is_finite() && scale > 0.0)) {
        return error("weight scales must be finite and positive");
    }
    Ok(())
}

fn count(table: &Table, id: usize) -> Result<usize, Error> {
    Ok(table.vector(id)?.map_or(0, |vector| vector.len))
}

fn short_string(table: &Table, id: usize) -> Result<String, Error> {
    if count(table, id)? > MAX_NAME_BYTES {
        return error("variable name too long");
    }
    table.string(id)
}

fn operators<'a>(graph: &Table<'a>) -> Result<Vec<Table<'a>>, Error> {
    if count(graph, 3)? > MAX_OPERATORS {
        return error("model has too many operators");
    }
    graph.tables(3)
}

fn padding(kind: u8, input: usize, filter: usize, stride: usize, dilation: usize) -> Result<(usize, usize), Error> {
    let effective = (filter - 1) * dilation + 1;
    let output = match kind {
        PADDING_SAME => input.div_ceil(stride),
        PADDING_VALID if input >= effective => (input - effective + stride) / stride,
        PADDING_VALID => 0,
        other => return error(format!("padding {other} is not supported")),
    };
    let needed = ((output.max(1) - 1) * stride + effective) as i64 - input as i64;
    Ok((output, (needed.max(0) / 2) as usize))
}

fn axis(value: i32, rank: usize) -> Result<usize, Error> {
    let resolved = if value < 0 { value + rank as i32 } else { value };
    if resolved < 0 || resolved as usize >= rank {
        return error(format!("axis {value} out of range"));
    }
    Ok(resolved as usize)
}

fn strides(shape: &[usize]) -> Vec<usize> {
    let mut result = vec![1; shape.len()];
    for index in (0..shape.len().saturating_sub(1)).rev() {
        result[index] = result[index + 1] * shape[index + 1];
    }
    result
}

fn logistic_table(input: &Quantization, output: &Quantization, unsigned_output: bool) -> Result<Box<[u8; 256]>, Error> {
    let input_scale = input.scale()?;
    let input_zero_point = input.zero_point()?;
    let inverse = 1.0f32 / output.scale()?;
    let output_zero_point = output.zero_point()? as f32;
    let (low, high) = if unsigned_output { (0, 255) } else { (-128, 127) };
    let mut table = Box::new([0u8; 256]);
    for value in -128i32..=127 {
        let real = input_scale * (value - input_zero_point) as f32;
        let exponential = f64::from(-real).exp() as f32;
        let probability = 1.0f32 / (1.0f32 + exponential);
        let quantized = ((probability * inverse).round() + output_zero_point) as i32;
        table[value as u8 as usize] = quantized.clamp(low, high) as u8;
    }
    Ok(table)
}

fn requantize_table(input: &Quantization, output: &Quantization, unsigned_output: bool) -> Result<Box<[u8; 256]>, Error> {
    let (multiplier, shift) = quantize_multiplier(f64::from(input.scale()?) / f64::from(output.scale()?));
    let input_zero_point = input.zero_point()?;
    let output_zero_point = output.zero_point()?;
    let (low, high) = if unsigned_output { (0, 255) } else { (-128, 127) };
    let mut table = Box::new([0u8; 256]);
    for value in -128i32..=127 {
        let scaled = multiply_by_quantized_multiplier(value - input_zero_point, multiplier, shift) + output_zero_point;
        table[value as u8 as usize] = scaled.clamp(low, high) as u8;
    }
    Ok(table)
}

struct Builder<'a> {
    tensors: Vec<TensorInfo<'a>>,
    resources: HashMap<usize, usize>,
    names: HashMap<(String, String), usize>,
    variable_sizes: Vec<Option<usize>>,
    memory: usize,
}

impl<'a> Builder<'a> {
    fn new(tensors: Vec<TensorInfo<'a>>) -> Self {
        Builder { tensors, resources: HashMap::new(), names: HashMap::new(), variable_sizes: Vec::new(), memory: 0 }
    }

    fn charge(&mut self, bytes: usize) -> Result<(), Error> {
        self.memory = self.memory.saturating_add(bytes);
        if self.memory > MAX_MEMORY_BYTES {
            return error("model needs too much memory");
        }
        Ok(())
    }

    fn variable(&mut self, container: String, name: String) -> usize {
        let next = self.names.len();
        let id = *self.names.entry((container, name)).or_insert(next);
        if id == self.variable_sizes.len() {
            self.variable_sizes.push(None);
        }
        id
    }

    fn tensor(&self, inputs: &[i32], position: usize) -> Result<usize, Error> {
        match inputs.get(position) {
            Some(&index) if index >= 0 && (index as usize) < self.tensors.len() => Ok(index as usize),
            _ => error(format!("operator input {position} missing")),
        }
    }

    fn info(&self, index: usize) -> &TensorInfo<'a> {
        &self.tensors[index]
    }

    fn activation(&self, index: usize) -> Result<(), Error> {
        let info = self.info(index);
        if !info.constant.is_empty() || info.kind != INT8 {
            return error(format!("tensor {index} must be a non-constant int8 tensor"));
        }
        Ok(())
    }

    fn resource(&self, index: usize) -> Result<usize, Error> {
        match self.resources.get(&index) {
            Some(&variable) => Ok(variable),
            None => error(format!("tensor {index} is not a variable handle")),
        }
    }

    fn same_quantization(&self, a: usize, b: usize) -> Result<(), Error> {
        if !self.info(a).quantization.same_as(&self.info(b).quantization) {
            return error(format!("tensors {a} and {b} differ in quantization"));
        }
        Ok(())
    }

    fn variable_size(&mut self, variable: usize, size: usize) -> Result<(), Error> {
        match self.variable_sizes[variable] {
            Some(known) if known != size => error(format!("variable {variable} used with sizes {known} and {size}")),
            _ => {
                self.variable_sizes[variable] = Some(size);
                Ok(())
            }
        }
    }

    fn convolution(&self, inputs: &[i32], outputs: &[i32], options: Option<Table>, depthwise: bool) -> Result<Step, Error> {
        let input = self.tensor(inputs, 0)?;
        let filter = self.tensor(inputs, 1)?;
        let output = self.tensor(outputs, 0)?;
        self.activation(input)?;
        self.activation(output)?;
        let options = match options {
            Some(options) => options,
            None => return error("convolution without options"),
        };
        let (padding_kind, stride_width, stride_height, depth_multiplier, activation, dilation_width, dilation_height) = if depthwise {
            (
                options.u8_or(0, 0)?,
                options.i32_or(1, 1)?,
                options.i32_or(2, 1)?,
                options.i32_or(3, 1)?,
                options.u8_or(4, 0)?,
                options.i32_or(5, 1)?,
                options.i32_or(6, 1)?,
            )
        } else {
            (options.u8_or(0, 0)?, options.i32_or(1, 1)?, options.i32_or(2, 1)?, 1, options.u8_or(3, 0)?, options.i32_or(4, 1)?, options.i32_or(5, 1)?)
        };
        let positive = [stride_width, stride_height, depth_multiplier, dilation_width, dilation_height];
        if positive.iter().any(|&value| !(1..=64).contains(&value)) {
            return error("convolution parameters out of range");
        }
        let input_info = self.info(input);
        let filter_info = self.info(filter);
        let output_info = self.info(output);
        if input_info.shape.len() != 4 || filter_info.shape.len() != 4 || output_info.shape.len() != 4 || input_info.shape[0] != 1 || output_info.shape[0] != 1 {
            return error("convolution needs 4-dimensional tensors with one batch");
        }
        let (input_height, input_width, input_channels) = (input_info.shape[1], input_info.shape[2], input_info.shape[3]);
        let (filter_height, filter_width) = (filter_info.shape[1], filter_info.shape[2]);
        let output_channels = output_info.shape[3];
        let depth_multiplier = depth_multiplier as usize;
        if depthwise {
            if filter_info.shape[0] != 1 || filter_info.shape[3] != output_channels || input_channels * depth_multiplier != output_channels {
                return error("depthwise filter shape does not match");
            }
        } else if filter_info.shape[0] != output_channels || filter_info.shape[3] != input_channels {
            return error("convolution filter shape does not match");
        }
        if filter_height == 0 || filter_width == 0 {
            return error("empty filter");
        }
        let (stride_height, stride_width) = (stride_height as usize, stride_width as usize);
        let (dilation_height, dilation_width) = (dilation_height as usize, dilation_width as usize);
        let (output_height, pad_height) = padding(padding_kind, input_height, filter_height, stride_height, dilation_height)?;
        let (output_width, pad_width) = padding(padding_kind, input_width, filter_width, stride_width, dilation_width)?;
        if output_info.shape[1] != output_height || output_info.shape[2] != output_width {
            return error("convolution output shape does not match");
        }
        let weights = filter_info.int8()?;
        let bias = match inputs.get(2) {
            Some(&index) if index >= 0 => self.info(self.tensor(inputs, 2)?).int32()?,
            _ => vec![0; output_channels],
        };
        if bias.len() != output_channels {
            return error("bias length does not match");
        }
        let filter_scales = &filter_info.quantization.scales;
        usable_scales(filter_scales, output_channels)?;
        if filter_info.quantization.zero_points.iter().any(|&point| point != 0) {
            return error("filter zero points must be zero");
        }
        let input_scale = f64::from(input_info.quantization.scale()?);
        let output_scale = f64::from(output_info.quantization.scale()?);
        let multipliers = (0..output_channels)
            .map(|channel| {
                let scale = f64::from(filter_scales[if filter_scales.len() == 1 { 0 } else { channel }]);
                quantize_multiplier(input_scale * scale / output_scale)
            })
            .collect();
        let (minimum, maximum) = activation_range(activation, &output_info.quantization)?;
        Ok(Step::Convolve(Box::new(Convolution {
            input,
            output,
            filter: weights,
            bias,
            input_height,
            input_width,
            input_channels,
            output_height,
            output_width,
            output_channels,
            filter_height,
            filter_width,
            stride_height,
            stride_width,
            dilation_height,
            dilation_width,
            pad_height,
            pad_width,
            depth_multiplier,
            depthwise,
            input_offset: -input_info.quantization.zero_point()?,
            output_offset: output_info.quantization.zero_point()?,
            multipliers,
            minimum,
            maximum,
        })))
    }

    fn dense(&self, inputs: &[i32], outputs: &[i32], options: Option<Table>) -> Result<Step, Error> {
        let input = self.tensor(inputs, 0)?;
        let weights = self.tensor(inputs, 1)?;
        let output = self.tensor(outputs, 0)?;
        self.activation(input)?;
        self.activation(output)?;
        let (activation, format) = match options {
            Some(options) => (options.u8_or(0, 0)?, options.u8_or(1, 0)?),
            None => (0, 0),
        };
        if format != 0 {
            return error("only the default weights format is supported");
        }
        let weight_info = self.info(weights);
        if weight_info.shape.len() != 2 {
            return error("fully connected weights must be 2-dimensional");
        }
        let (units, depth) = (weight_info.shape[0], weight_info.shape[1]);
        let input_info = self.info(input);
        let output_info = self.info(output);
        if depth == 0 || !input_info.elements().is_multiple_of(depth) {
            return error("fully connected input does not match the weights");
        }
        let batches = input_info.elements() / depth;
        if output_info.elements() != batches * units {
            return error("fully connected output does not match");
        }
        let bias = match inputs.get(2) {
            Some(&index) if index >= 0 => self.info(self.tensor(inputs, 2)?).int32()?,
            _ => vec![0; units],
        };
        if bias.len() != units {
            return error("bias length does not match");
        }
        let scales = &weight_info.quantization.scales;
        usable_scales(scales, units)?;
        if weight_info.quantization.zero_points.windows(2).any(|pair| pair[0] != pair[1]) {
            return error("fully connected weights need one zero point");
        }
        let input_scale = f64::from(input_info.quantization.scale()?);
        let output_scale = f64::from(output_info.quantization.scale()?);
        let multipliers = (0..units)
            .map(|unit| quantize_multiplier(input_scale * f64::from(scales[if scales.len() == 1 { 0 } else { unit }]) / output_scale))
            .collect();
        let (minimum, maximum) = activation_range(activation, &output_info.quantization)?;
        Ok(Step::Dense(Box::new(Dense {
            input,
            output,
            weights: weight_info.int8()?,
            bias,
            depth,
            units,
            batches,
            input_offset: -input_info.quantization.zero_point()?,
            weight_offset: -weight_info.quantization.zero_point()?,
            output_offset: output_info.quantization.zero_point()?,
            multipliers,
            minimum,
            maximum,
        })))
    }

    fn concatenation(&self, inputs: &[i32], outputs: &[i32], options: Option<Table>) -> Result<Step, Error> {
        let output = self.tensor(outputs, 0)?;
        self.activation(output)?;
        let (requested, activation) = match options {
            Some(options) => (options.i32_or(0, 0)?, options.u8_or(1, 0)?),
            None => (0, 0),
        };
        if activation != ACTIVATION_NONE {
            return error("fused activation in concatenation is not supported");
        }
        let shape = self.info(output).shape.clone();
        let dimension = axis(requested, shape.len())?;
        let outer: usize = shape[..dimension].iter().product();
        let mut parts = Vec::new();
        let mut along = 0;
        for position in 0..inputs.len() {
            let input = self.tensor(inputs, position)?;
            self.activation(input)?;
            self.same_quantization(input, output)?;
            let input_shape = &self.info(input).shape;
            if input_shape.len() != shape.len() || (0..shape.len()).any(|d| d != dimension && input_shape[d] != shape[d]) {
                return error("concatenation shapes do not match");
            }
            along += input_shape[dimension];
            parts.push((input, input_shape[dimension..].iter().product()));
        }
        if along != shape[dimension] {
            return error("concatenation size does not match");
        }
        Ok(Step::Concatenate { inputs: parts, output, outer })
    }

    fn strided_slice(&self, inputs: &[i32], outputs: &[i32], options: Option<Table>) -> Result<Step, Error> {
        let input = self.tensor(inputs, 0)?;
        let output = self.tensor(outputs, 0)?;
        self.activation(input)?;
        self.activation(output)?;
        self.same_quantization(input, output)?;
        let begins = self.info(self.tensor(inputs, 1)?).int32()?;
        let ends = self.info(self.tensor(inputs, 2)?).int32()?;
        let steps = self.info(self.tensor(inputs, 3)?).int32()?;
        let (begin_mask, end_mask, others) = match options {
            Some(options) => (
                options.i32_or(0, 0)?,
                options.i32_or(1, 0)?,
                options.i32_or(2, 0)? | options.i32_or(3, 0)? | options.i32_or(4, 0)? | i32::from(options.bool_or(5, false)?),
            ),
            None => (0, 0, 0),
        };
        if others != 0 {
            return error("strided slice masks other than begin and end are not supported");
        }
        let shape = self.info(input).shape.clone();
        let rank = shape.len();
        if begins.len() != rank || ends.len() != rank || steps.len() != rank {
            return error("strided slice parameters do not match the rank");
        }
        let mut ranges = Vec::with_capacity(rank);
        for dimension in 0..rank {
            let size = shape[dimension] as i64;
            let step = i64::from(steps[dimension]);
            if step <= 0 {
                return error("only positive strides are supported");
            }
            let resolve = |value: i32| {
                let value = i64::from(value);
                (if value < 0 { value + size } else { value }).clamp(0, size)
            };
            let start = if begin_mask & (1 << dimension) != 0 { 0 } else { resolve(begins[dimension]) };
            let stop = if end_mask & (1 << dimension) != 0 { size } else { resolve(ends[dimension]) };
            let count = if stop > start { (stop - start + step - 1) / step } else { 0 };
            ranges.push((start as usize, step as usize, count as usize));
        }
        let counts: Vec<usize> = ranges.iter().map(|range| range.2).collect();
        if counts.iter().product::<usize>() != self.info(output).elements() {
            return error("strided slice output does not match");
        }
        let input_strides = strides(&shape);
        let total: usize = counts.iter().product();
        let mut indices = Vec::with_capacity(total);
        let mut position = vec![0usize; rank];
        for _ in 0..total {
            let offset: usize = (0..rank).map(|d| (ranges[d].0 + position[d] * ranges[d].1) * input_strides[d]).sum();
            indices.push(offset as u32);
            for d in (0..rank).rev() {
                position[d] += 1;
                if position[d] < counts[d] {
                    break;
                }
                position[d] = 0;
            }
        }
        Ok(Step::Gather { input, output, indices })
    }

    fn split(&self, inputs: &[i32], outputs: &[i32]) -> Result<Step, Error> {
        let input = self.tensor(inputs, 0)?;
        self.activation(input)?;
        let sizes = self.info(self.tensor(inputs, 1)?).int32()?;
        let requested = match self.info(self.tensor(inputs, 2)?).int32()?.as_slice() {
            [value] => *value,
            _ => return error("split axis must be a single value"),
        };
        let shape = self.info(input).shape.clone();
        let dimension = axis(requested, shape.len())?;
        if sizes.len() != outputs.len() {
            return error("split sizes do not match the outputs");
        }
        if sizes.iter().any(|&size| size < -1) || sizes.iter().filter(|&&size| size == -1).count() > 1 {
            return error("split sizes may hold one -1 and no other negative value");
        }
        let outer: usize = shape[..dimension].iter().product();
        let mut parts = Vec::new();
        let mut along = 0;
        for position in 0..outputs.len() {
            let output = self.tensor(outputs, position)?;
            self.activation(output)?;
            self.same_quantization(input, output)?;
            let output_shape = &self.info(output).shape;
            if output_shape.len() != shape.len() || (0..shape.len()).any(|d| d != dimension && output_shape[d] != shape[d]) {
                return error("split shapes do not match");
            }
            if sizes[position] >= 0 && sizes[position] as usize != output_shape[dimension] {
                return error("split size does not match its output");
            }
            along += output_shape[dimension];
            parts.push((output, output_shape[dimension..].iter().product()));
        }
        if along != shape[dimension] {
            return error("split sizes do not add up");
        }
        Ok(Step::Split { input, outputs: parts, outer })
    }

    fn lookup(&self, inputs: &[i32], outputs: &[i32], logistic: bool) -> Result<Step, Error> {
        let input = self.tensor(inputs, 0)?;
        let output = self.tensor(outputs, 0)?;
        self.activation(input)?;
        let output_info = self.info(output);
        if !output_info.constant.is_empty() || !(output_info.kind == INT8 || output_info.kind == UINT8) {
            return error(format!("tensor {output} must be a non-constant int8 or uint8 tensor"));
        }
        if self.info(input).elements() != output_info.elements() {
            return error("lookup operators need an input of the output's size");
        }
        let input_quantization = &self.info(input).quantization;
        let output_quantization = &self.info(output).quantization;
        let unsigned = self.info(output).kind == UINT8;
        let table = if logistic {
            logistic_table(input_quantization, output_quantization, unsigned)?
        } else {
            requantize_table(input_quantization, output_quantization, unsigned)?
        };
        Ok(Step::Lookup { input, output, table })
    }
}

fn parse_tensors<'a>(data: &'a [u8], graph: &Table<'a>, buffers: &[Table<'a>]) -> Result<Vec<TensorInfo<'a>>, Error> {
    if count(graph, 0)? > MAX_TENSORS {
        return error("model has too many tensors");
    }
    let mut parameters = 0usize;
    graph
        .tables(0)?
        .into_iter()
        .map(|tensor| {
            if count(&tensor, 0)? > MAX_RANK {
                return error("tensor rank too high");
            }
            let shape: Vec<usize> = tensor
                .i32s(0)?
                .into_iter()
                .map(|dimension| if dimension < 0 { error("dynamic shapes are not supported") } else { Ok(dimension as usize) })
                .collect::<Result<_, _>>()?;
            if shape.iter().try_fold(1usize, |total, &d| total.checked_mul(d)).is_none_or(|total| total > MAX_TENSOR_ELEMENTS) {
                return error("tensor too large");
            }
            let buffer = tensor.u32_or(2, 0)? as usize;
            let constant = match buffers.get(buffer) {
                Some(table) => {
                    let inline = table.bytes(0)?;
                    let offset = table.u64_or(1, 0)?;
                    if inline.is_empty() && offset > 1 {
                        let size = table.u64_or(2, 0)?;
                        match offset.checked_add(size).and_then(|end| data.get(offset as usize..end as usize)) {
                            Some(slice) => slice,
                            None => return error("buffer out of range"),
                        }
                    } else {
                        inline
                    }
                }
                None => return error("tensor buffer index out of range"),
            };
            let quantization = match tensor.table(4)? {
                Some(table) => {
                    parameters = parameters.saturating_add(count(&table, 2)?).saturating_add(count(&table, 3)?);
                    if parameters > MAX_QUANTIZATION_PARAMETERS {
                        return error("model has too many quantization parameters");
                    }
                    Quantization { scales: table.f32s(2)?, zero_points: table.i64s(3)? }
                }
                None => Quantization::default(),
            };
            let kind = tensor.u8_or(1, 0)?;
            if !zero_points_fit(kind, &quantization) {
                return error("zero point out of range for its type");
            }
            Ok(TensorInfo { shape, kind, constant, quantization })
        })
        .collect()
}

fn operator_code(code: &Table) -> Result<i32, Error> {
    Ok(i32::from(code.i8_or(0, 0)?).max(code.i32_or(3, 0)?))
}

impl Model {
    pub fn parse(data: &[u8]) -> Result<Model, Error> {
        let root = Table::root(data)?;
        let codes: Vec<i32> = root.tables(1)?.iter().map(operator_code).collect::<Result<_, _>>()?;
        let graphs = root.tables(2)?;
        let buffers = root.tables(4)?;
        let main = match graphs.first() {
            Some(graph) => *graph,
            None => return error("model has no subgraph"),
        };
        let mut builder = Builder::new(parse_tensors(data, &main, &buffers)?);
        let mut initial_values: Vec<(usize, Vec<i8>)> = Vec::new();
        let mut steps = Vec::new();
        let mut initialised = false;
        for operator in operators(&main)? {
            let index = operator.u32_or(0, 0)? as usize;
            let code = match codes.get(index) {
                Some(&code) => code,
                None => return error("operator code index out of range"),
            };
            let inputs = operator.i32s(1)?;
            let outputs = operator.i32s(2)?;
            let options = operator.table(4)?;
            let step = match code {
                CALL_ONCE => {
                    if initialised {
                        return error("more than one initialisation call");
                    }
                    let graph_index = options.map(|table| table.i32_or(0, 0)).transpose()?.unwrap_or(0);
                    let graph = match usize::try_from(graph_index).ok().and_then(|index| graphs.get(index)) {
                        Some(graph) if graph_index > 0 => *graph,
                        _ => return error("initialisation subgraph out of range"),
                    };
                    initial_values = Self::initialisation(data, &graph, &buffers, &codes, &mut builder)?;
                    initialised = true;
                    None
                }
                VAR_HANDLE => {
                    let output = builder.tensor(&outputs, 0)?;
                    if builder.info(output).kind != RESOURCE {
                        return error("variable handle output must be a resource");
                    }
                    let (container, name) = match options {
                        Some(table) => (short_string(&table, 0)?, short_string(&table, 1)?),
                        None => (String::new(), String::new()),
                    };
                    let variable = builder.variable(container, name);
                    builder.resources.insert(output, variable);
                    None
                }
                READ_VARIABLE => {
                    let variable = builder.resource(builder.tensor(&inputs, 0)?)?;
                    let output = builder.tensor(&outputs, 0)?;
                    builder.activation(output)?;
                    builder.variable_size(variable, builder.info(output).elements())?;
                    Some(Step::Copy { from: Slot::Variable(variable), to: Slot::Tensor(output) })
                }
                ASSIGN_VARIABLE => {
                    let variable = builder.resource(builder.tensor(&inputs, 0)?)?;
                    let value = builder.tensor(&inputs, 1)?;
                    builder.activation(value)?;
                    builder.variable_size(variable, builder.info(value).elements())?;
                    Some(Step::Copy { from: Slot::Tensor(value), to: Slot::Variable(variable) })
                }
                RESHAPE => {
                    let input = builder.tensor(&inputs, 0)?;
                    let output = builder.tensor(&outputs, 0)?;
                    builder.activation(input)?;
                    builder.activation(output)?;
                    builder.same_quantization(input, output)?;
                    if builder.info(input).elements() != builder.info(output).elements() {
                        return error("reshape changes the size");
                    }
                    Some(Step::Copy { from: Slot::Tensor(input), to: Slot::Tensor(output) })
                }
                CONCATENATION => Some(builder.concatenation(&inputs, &outputs, options)?),
                STRIDED_SLICE => Some(builder.strided_slice(&inputs, &outputs, options)?),
                SPLIT_V => Some(builder.split(&inputs, &outputs)?),
                CONV_2D => Some(builder.convolution(&inputs, &outputs, options, false)?),
                DEPTHWISE_CONV_2D => Some(builder.convolution(&inputs, &outputs, options, true)?),
                FULLY_CONNECTED => Some(builder.dense(&inputs, &outputs, options)?),
                LOGISTIC => Some(builder.lookup(&inputs, &outputs, true)?),
                QUANTIZE => Some(builder.lookup(&inputs, &outputs, false)?),
                other => return error(format!("operator {other} is not supported")),
            };
            if let Some(step) = step {
                if step.aliased() {
                    return error("an operator writes into its own input");
                }
                builder.charge(step.footprint())?;
                steps.push(step);
            }
        }
        let graph_inputs = main.i32s(1)?;
        let graph_outputs = main.i32s(2)?;
        if graph_inputs.len() != 1 || graph_outputs.len() != 1 {
            return error("model must have one input and one output");
        }
        let input = builder.tensor(&graph_inputs, 0)?;
        let output = builder.tensor(&graph_outputs, 0)?;
        builder.activation(input)?;
        let input_info = builder.info(input);
        if input_info.kind != INT8 || input_info.shape.len() != 3 || input_info.shape[0] != 1 {
            return error("model input must be int8 [1, stride, features]");
        }
        let (stride, features) = (input_info.shape[1], input_info.shape[2]);
        let output_info = builder.info(output);
        if output_info.kind != UINT8 || !output_info.constant.is_empty() || output_info.elements() != 1 {
            return error("model output must be a single non-constant uint8 value");
        }
        let mut initial = vec![Vec::new(); builder.variable_sizes.len()];
        for (variable, value) in initial_values {
            initial[variable] = value;
        }
        for (variable, size) in builder.variable_sizes.iter().enumerate() {
            match size {
                Some(size) if initial[variable].len() == *size => {}
                Some(_) => return error(format!("variable {variable} is not initialised to its size")),
                None => {}
            }
        }
        let arena: usize = builder.tensors.iter().filter(|info| info.constant.is_empty()).map(TensorInfo::elements).sum();
        let state: usize = initial.iter().map(Vec::len).sum();
        builder.charge(arena.saturating_add(state))?;
        let tensors = builder.tensors.iter().map(|info| if info.constant.is_empty() { vec![0i8; info.elements()] } else { Vec::new() }).collect();
        let model = Model { steps, tensors, variables: initial.clone(), initial, input, output, stride, features };
        if model.work() > MAX_WORK_PER_INVOKE {
            return error("model needs too much work per inference");
        }
        Ok(model)
    }

    fn work(&self) -> usize {
        self.steps
            .iter()
            .map(|step| match step {
                Step::Copy { to: Slot::Tensor(index), .. } | Step::Concatenate { output: index, .. } | Step::Lookup { output: index, .. } => self.tensors[*index].len(),
                Step::Copy { to: Slot::Variable(index), .. } => self.variables[*index].len(),
                Step::Gather { indices, .. } => indices.len(),
                Step::Split { input, .. } => self.tensors[*input].len(),
                Step::Convolve(c) => product(&[c.output_height, c.output_width, c.output_channels, c.filter_height, c.filter_width, if c.depthwise { 1 } else { c.input_channels }]),
                Step::Dense(dense) => product(&[dense.batches, dense.units, dense.depth]),
            })
            .fold(0, usize::saturating_add)
    }

    fn initialisation<'a>(data: &'a [u8], graph: &Table<'a>, buffers: &[Table<'a>], codes: &[i32], builder: &mut Builder<'a>) -> Result<Vec<(usize, Vec<i8>)>, Error> {
        let tensors = parse_tensors(data, graph, buffers)?;
        let mut handles = HashMap::new();
        let mut values = Vec::new();
        for operator in operators(graph)? {
            let code = match codes.get(operator.u32_or(0, 0)? as usize) {
                Some(&code) => code,
                None => return error("operator code index out of range"),
            };
            let inputs = operator.i32s(1)?;
            let outputs = operator.i32s(2)?;
            let at = |list: &[i32], position: usize| match list.get(position) {
                Some(&index) if index >= 0 && (index as usize) < tensors.len() => Ok(index as usize),
                _ => error("initialisation operator input missing"),
            };
            match code {
                VAR_HANDLE => {
                    let (container, name) = match operator.table(4)? {
                        Some(table) => (short_string(&table, 0)?, short_string(&table, 1)?),
                        None => (String::new(), String::new()),
                    };
                    handles.insert(at(&outputs, 0)?, builder.variable(container, name));
                }
                ASSIGN_VARIABLE => {
                    let variable = match handles.get(&at(&inputs, 0)?) {
                        Some(&variable) => variable,
                        None => return error("initialisation assigns an unknown variable"),
                    };
                    let source = &tensors[at(&inputs, 1)?];
                    builder.charge(source.constant.len())?;
                    let value = source.int8()?;
                    builder.variable_size(variable, value.len())?;
                    values.push((variable, value));
                }
                other => return error(format!("operator {other} is not supported during initialisation")),
            }
        }
        Ok(values)
    }

    pub fn reset(&mut self) {
        for (variable, initial) in self.variables.iter_mut().zip(&self.initial) {
            variable.copy_from_slice(initial);
        }
    }

    pub fn input_mut(&mut self) -> &mut [i8] {
        &mut self.tensors[self.input]
    }

    pub fn invoke(&mut self) -> u8 {
        let mut steps = std::mem::take(&mut self.steps);
        for step in &mut steps {
            self.run(step);
        }
        self.steps = steps;
        self.tensors[self.output][0] as u8
    }

    fn run(&mut self, step: &Step) {
        match step {
            Step::Copy { from, to } => {
                let source = match *from {
                    Slot::Tensor(index) => std::mem::take(&mut self.tensors[index]),
                    Slot::Variable(index) => std::mem::take(&mut self.variables[index]),
                };
                match *to {
                    Slot::Tensor(index) => self.tensors[index].copy_from_slice(&source),
                    Slot::Variable(index) => self.variables[index].copy_from_slice(&source),
                }
                match *from {
                    Slot::Tensor(index) => self.tensors[index] = source,
                    Slot::Variable(index) => self.variables[index] = source,
                }
            }
            Step::Concatenate { inputs, output, outer } => {
                let mut target = std::mem::take(&mut self.tensors[*output]);
                let mut position = 0;
                for block in 0..*outer {
                    for &(input, size) in inputs {
                        target[position..position + size].copy_from_slice(&self.tensors[input][block * size..(block + 1) * size]);
                        position += size;
                    }
                }
                self.tensors[*output] = target;
            }
            Step::Gather { input, output, indices } => {
                let mut target = std::mem::take(&mut self.tensors[*output]);
                let source = &self.tensors[*input];
                for (value, &index) in target.iter_mut().zip(indices) {
                    *value = source[index as usize];
                }
                self.tensors[*output] = target;
            }
            Step::Split { input, outputs, outer } => {
                let source = std::mem::take(&mut self.tensors[*input]);
                let mut position = 0;
                for block in 0..*outer {
                    for &(output, size) in outputs {
                        self.tensors[output][block * size..(block + 1) * size].copy_from_slice(&source[position..position + size]);
                        position += size;
                    }
                }
                self.tensors[*input] = source;
            }
            Step::Convolve(convolution) => {
                let mut target = std::mem::take(&mut self.tensors[convolution.output]);
                convolution.run(&self.tensors[convolution.input], &mut target);
                self.tensors[convolution.output] = target;
            }
            Step::Dense(dense) => {
                let mut target = std::mem::take(&mut self.tensors[dense.output]);
                dense.run(&self.tensors[dense.input], &mut target);
                self.tensors[dense.output] = target;
            }
            Step::Lookup { input, output, table } => {
                let mut target = std::mem::take(&mut self.tensors[*output]);
                for (value, &source) in target.iter_mut().zip(&self.tensors[*input]) {
                    *value = table[source as u8 as usize] as i8;
                }
                self.tensors[*output] = target;
            }
        }
    }
}

impl Convolution {
    fn run(&self, input: &[i8], output: &mut [i8]) {
        for out_y in 0..self.output_height {
            for out_x in 0..self.output_width {
                for channel in 0..self.output_channels {
                    let mut sum = self.bias[channel];
                    for filter_y in 0..self.filter_height {
                        let in_y = (out_y * self.stride_height + filter_y * self.dilation_height) as isize - self.pad_height as isize;
                        if in_y < 0 || in_y as usize >= self.input_height {
                            continue;
                        }
                        for filter_x in 0..self.filter_width {
                            let in_x = (out_x * self.stride_width + filter_x * self.dilation_width) as isize - self.pad_width as isize;
                            if in_x < 0 || in_x as usize >= self.input_width {
                                continue;
                            }
                            let base = (in_y as usize * self.input_width + in_x as usize) * self.input_channels;
                            if self.depthwise {
                                let weight = self.filter[(filter_y * self.filter_width + filter_x) * self.output_channels + channel];
                                let value = input[base + channel / self.depth_multiplier];
                                sum = sum.wrapping_add(i32::from(weight) * (i32::from(value) + self.input_offset));
                            } else {
                                let filter_base = ((channel * self.filter_height + filter_y) * self.filter_width + filter_x) * self.input_channels;
                                let weights = &self.filter[filter_base..filter_base + self.input_channels];
                                let values = &input[base..base + self.input_channels];
                                for (&weight, &value) in weights.iter().zip(values) {
                                    sum = sum.wrapping_add(i32::from(weight) * (i32::from(value) + self.input_offset));
                                }
                            }
                        }
                    }
                    let (multiplier, shift) = self.multipliers[channel];
                    let scaled = (multiply_by_quantized_multiplier(sum, multiplier, shift) + self.output_offset).clamp(self.minimum, self.maximum);
                    output[(out_y * self.output_width + out_x) * self.output_channels + channel] = scaled as i8;
                }
            }
        }
    }
}

impl Dense {
    fn run(&self, input: &[i8], output: &mut [i8]) {
        for batch in 0..self.batches {
            let values = &input[batch * self.depth..(batch + 1) * self.depth];
            for unit in 0..self.units {
                let weights = &self.weights[unit * self.depth..(unit + 1) * self.depth];
                let mut sum = self.bias[unit];
                for (&weight, &value) in weights.iter().zip(values) {
                    sum = sum.wrapping_add((i32::from(weight) + self.weight_offset) * (i32::from(value) + self.input_offset));
                }
                let (multiplier, shift) = self.multipliers[unit];
                let scaled = (multiply_by_quantized_multiplier(sum, multiplier, shift) + self.output_offset).clamp(self.minimum, self.maximum);
                output[batch * self.units + unit] = scaled as i8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipliers_follow_the_reference_rounding() {
        assert_eq!(quantize_multiplier(0.5), (1 << 30, 0));
        assert_eq!(quantize_multiplier(1.0), (1 << 30, 1));
        assert_eq!(quantize_multiplier(0.0), (0, 0));
        let (multiplier, shift) = quantize_multiplier(0.000_123);
        assert!(multiplier >= 1 << 30 && shift == -12);
        assert_eq!(multiply_by_quantized_multiplier(100, 1 << 30, 0), 50);
        assert_eq!(multiply_by_quantized_multiplier(3, 1 << 30, -1), 1);
        assert_eq!(multiply_by_quantized_multiplier(-3, 1 << 30, -1), -1);
        assert_eq!(multiply_by_quantized_multiplier(5, 1 << 30, -1), 2);
        assert_eq!(multiply_by_quantized_multiplier(6, 1 << 30, -1), 2);
        assert_eq!(multiply_by_quantized_multiplier(-6, 1 << 30, -1), -2);
        assert_eq!(multiply_by_quantized_multiplier(i32::MIN, i32::MIN, 0), i32::MAX);
    }

    #[test]
    fn rounding_division_rounds_half_away_from_zero() {
        assert_eq!(rounding_divide_by_power_of_two(5, 1), 3);
        assert_eq!(rounding_divide_by_power_of_two(-5, 1), -3);
        assert_eq!(rounding_divide_by_power_of_two(4, 2), 1);
        assert_eq!(rounding_divide_by_power_of_two(-6, 2), -2);
    }

    #[test]
    fn padding_matches_the_reference() {
        assert_eq!(padding(PADDING_VALID, 5, 5, 3, 1).unwrap(), (1, 0));
        assert_eq!(padding(PADDING_SAME, 1, 1, 1, 1).unwrap(), (1, 0));
        assert_eq!(padding(PADDING_SAME, 5, 3, 1, 1).unwrap(), (5, 1));
        assert_eq!(padding(PADDING_VALID, 9, 9, 1, 1).unwrap(), (1, 0));
    }

    #[test]
    fn logistic_table_is_monotonic_and_saturates() {
        let input = Quantization { scales: vec![0.1], zero_points: vec![0] };
        let output = Quantization { scales: vec![1.0 / 256.0], zero_points: vec![-128] };
        let table = logistic_table(&input, &output, false).unwrap();
        assert_eq!(table[0], 0);
        assert_eq!(table[128] as i8, -128);
        assert_eq!(table[127] as i8, 127);
        let values: Vec<i8> = (-128i32..=127).map(|v| table[v as u8 as usize] as i8).collect();
        assert!(values.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn requantize_moves_int8_to_uint8() {
        let input = Quantization { scales: vec![1.0 / 256.0], zero_points: vec![-128] };
        let output = Quantization { scales: vec![1.0 / 256.0], zero_points: vec![0] };
        let table = requantize_table(&input, &output, true).unwrap();
        assert_eq!(table[(-128i8) as u8 as usize], 0);
        assert_eq!(table[0], 128);
        assert_eq!(table[127], 255);
    }

    fn tensor(shape: &[usize], kind: u8, constant: &'static [u8], scale: f32) -> TensorInfo<'static> {
        TensorInfo { shape: shape.to_vec(), kind, constant, quantization: Quantization { scales: vec![scale], zero_points: vec![0] } }
    }

    fn graph() -> Builder<'static> {
        Builder::new(vec![
            tensor(&[1, 4], INT8, &[], 0.1),
            tensor(&[1, 4], INT8, &[], 0.1),
            tensor(&[1, 4], UINT8, &[], 1.0 / 256.0),
            tensor(&[4, 4], INT8, &[1; 16], 0.0),
            tensor(&[4, 4], INT8, &[1; 16], f32::NAN),
            tensor(&[4, 4], INT8, &[1; 16], 0.1),
            tensor(&[1, 2], INT8, &[], 0.1),
            tensor(&[1, 2], INT8, &[], 0.1),
            tensor(&[2], INT32, &[255; 8], 0.0),
            tensor(&[2], INT32, &[2, 0, 0, 0, 255, 255, 255, 255], 0.0),
            tensor(&[2], INT32, &[2, 0, 0, 0, 254, 255, 255, 255], 0.0),
            tensor(&[1], INT32, &[1, 0, 0, 0], 0.0),
        ])
    }

    #[test]
    fn refuses_unusable_weight_scales() {
        let builder = graph();
        assert!(builder.dense(&[0, 3], &[1], None).is_err());
        assert!(builder.dense(&[0, 4], &[1], None).is_err());
        assert!(builder.dense(&[0, 5], &[1], None).is_ok());
        let mut builder = graph();
        builder.tensors[5].quantization = Quantization { scales: vec![0.1; 4], zero_points: vec![0, 0, 1, 0] };
        assert!(builder.dense(&[0, 5], &[1], None).is_err());
        builder.tensors[5].quantization.zero_points = vec![1; 4];
        assert!(builder.dense(&[0, 5], &[1], None).is_ok());
    }

    #[test]
    fn uint8_is_only_a_lookup_output() {
        let builder = graph();
        assert!(builder.dense(&[0, 5], &[2], None).is_err());
        assert!(builder.dense(&[2, 5], &[1], None).is_err());
        assert!(builder.lookup(&[0], &[2], false).is_ok());
        assert!(builder.lookup(&[2], &[0], false).is_err());
        assert!(builder.lookup(&[0], &[5], false).is_err());
    }

    #[test]
    fn split_sizes_hold_at_most_one_wildcard() {
        let builder = graph();
        assert!(builder.split(&[0, 8, 11], &[6, 7]).is_err());
        assert!(builder.split(&[0, 9, 11], &[6, 7]).is_ok());
        assert!(builder.split(&[0, 10, 11], &[6, 7]).is_err());
    }

    #[test]
    fn steps_never_write_into_their_input() {
        let builder = graph();
        assert!(builder.lookup(&[0], &[0], false).unwrap().aliased());
        assert!(!builder.lookup(&[0], &[1], false).unwrap().aliased());
        assert!(Step::Split { input: 0, outputs: vec![(1, 2), (0, 2)], outer: 1 }.aliased());
        assert!(Step::Concatenate { inputs: vec![(6, 2), (7, 2)], output: 7, outer: 1 }.aliased());
        assert!(Step::Copy { from: Slot::Tensor(1), to: Slot::Tensor(1) }.aliased());
        assert!(!Step::Copy { from: Slot::Variable(1), to: Slot::Tensor(1) }.aliased());
    }

    #[test]
    fn zero_points_and_activation_ranges_stay_in_range() {
        let quantization = |point| Quantization { scales: vec![0.1], zero_points: vec![point] };
        assert!(zero_points_fit(INT8, &quantization(-128)));
        assert!(!zero_points_fit(INT8, &quantization(128)));
        assert!(zero_points_fit(UINT8, &quantization(255)));
        assert!(!zero_points_fit(UINT8, &quantization(-1)));
        assert_eq!(activation_range(ACTIVATION_RELU, &quantization(127)).unwrap(), (127, 127));
        assert_eq!(activation_range(ACTIVATION_RELU, &quantization(200)).unwrap(), (127, 127));
    }

    #[test]
    fn memory_has_a_budget() {
        let mut builder = graph();
        assert!(builder.charge(MAX_MEMORY_BYTES).is_ok());
        assert!(builder.charge(1).is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(Model::parse(&[]).is_err());
        assert!(Model::parse(&[4, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }
}
