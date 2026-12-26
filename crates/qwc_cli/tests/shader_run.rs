// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


//! Runs compute shaders written in QW on a Vulkan device and checks what they write. Each test
//! is skipped, with a note, when the machine has no Vulkan 1.3 device.


use std::ffi::CStr;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use ash::vk;


const VULKAN_TRIPLE: &str = "spirv64-unknown-vulkan";

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);


/// A shader gives the same with and without optimization.
fn at_every_level(test: fn(&str)) {
	["-O0", "-O2"].into_iter().for_each(test);
}

/// Compiles `src` to SPIR-V and returns its words.
fn compile(name: &str, level: &str, src: &str) -> Vec<u32> {
	let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
	let dir = std::env::temp_dir().join(format!("qw_shader_run_{name}_{}_{id}", std::process::id()));
	let _ = fs::remove_dir_all(&dir);
	fs::create_dir_all(dir.join("out")).unwrap();
	let main = dir.join("main.qw");
	fs::write(&main, src).unwrap();
	let spv: PathBuf = dir.join("main.spv");
	let out = Command::new(env!("CARGO_BIN_EXE_qw"))
		.args(["compile", level, "--path"])
		.arg(&main)
		.arg("--outdir")
		.arg(dir.join("out"))
		.args(["--target", VULKAN_TRIPLE, "-o"])
		.arg(&spv)
		.output()
		.expect("failed to run the QW compiler");
	assert!(
		out.status.success(),
		"SPIR-V compilation failed:\n{}",
		String::from_utf8_lossy(&out.stderr)
	);
	let bytes = fs::read(&spv).unwrap();
	let (words, rest) = bytes.as_chunks::<4>();
	assert!(rest.is_empty(), "a SPIR-V module is made of 32-bit words");
	words.iter().map(|&w| u32::from_le_bytes(w)).collect()
}


/// A host-visible buffer, mapped for its whole life.
struct Buffer {
	buffer: vk::Buffer,
	memory: vk::DeviceMemory,
	ptr: *mut u8,
	size: usize,
	address: u64,
}

impl Buffer {
	fn write<T: Copy>(&self, offset: usize, values: &[T]) {
		let len = std::mem::size_of_val(values);
		assert!(offset + len <= self.size);
		// SAFETY: the mapping covers `size` bytes and is not read by the device meanwhile
		unsafe {
			std::ptr::copy_nonoverlapping(values.as_ptr() as *const u8, self.ptr.add(offset), len);
		}
	}

	fn read<T: Copy + Default>(&self, offset: usize, count: usize) -> Vec<T> {
		let mut out = vec![T::default(); count];
		let len = std::mem::size_of_val(out.as_slice());
		assert!(offset + len <= self.size);
		// SAFETY: as in `write`; the device is idle when the tests read
		unsafe {
			std::ptr::copy_nonoverlapping(self.ptr.add(offset), out.as_mut_ptr() as *mut u8, len);
		}
		out
	}
}


/// A Vulkan 1.3 device with one compute queue, and buffer device addresses.
struct Gpu {
	_entry: ash::Entry,
	instance: ash::Instance,
	physical: vk::PhysicalDevice,
	device: ash::Device,
	queue: vk::Queue,
	pool: vk::CommandPool,
	buffers: Vec<Buffer>,
}

impl Gpu {
	/// The first device that can run the tests, or `None` with the reason.
	fn new() -> Result<Self, String> {
		// SAFETY: the calls follow the Vulkan specification; every handle is destroyed in `drop`
		unsafe {
			let entry = ash::Entry::load().map_err(|e| format!("no Vulkan loader: {e}"))?;
			let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
			let instance = entry
				.create_instance(
					&vk::InstanceCreateInfo::default().application_info(&app),
					None,
				)
				.map_err(|e| format!("no Vulkan instance: {e}"))?;

			let found = instance
				.enumerate_physical_devices()
				.unwrap_or_default()
				.into_iter()
				.find_map(|physical| {
					if instance
						.get_physical_device_properties(physical)
						.api_version
						< vk::API_VERSION_1_3
					{
						return None;
					}
					let family = instance
						.get_physical_device_queue_family_properties(physical)
						.iter()
						.position(|f| f.queue_flags.contains(vk::QueueFlags::COMPUTE))?;
					Some((physical, family as u32))
				});
			let Some((physical, family)) = found else {
				instance.destroy_instance(None);
				return Err("no Vulkan 1.3 device with a compute queue".to_string());
			};

			let priorities = [1.0];
			let queues = [vk::DeviceQueueCreateInfo::default()
				.queue_family_index(family)
				.queue_priorities(&priorities)];
			let features = vk::PhysicalDeviceFeatures::default().shader_int64(true);
			let mut features12 = vk::PhysicalDeviceVulkan12Features::default()
				.buffer_device_address(true)
				.scalar_block_layout(true)
				.runtime_descriptor_array(true)
				.shader_sampled_image_array_non_uniform_indexing(true);
			let mut features13 =
				vk::PhysicalDeviceVulkan13Features::default().shader_demote_to_helper_invocation(true);
			let info = vk::DeviceCreateInfo::default()
				.queue_create_infos(&queues)
				.enabled_features(&features)
				.push_next(&mut features12)
				.push_next(&mut features13);
			let device = match instance.create_device(physical, &info, None) {
				Ok(device) => device,
				Err(e) => {
					instance.destroy_instance(None);
					return Err(format!("the device lacks a needed feature: {e}"));
				}
			};
			let queue = device.get_device_queue(family, 0);
			let pool = device
				.create_command_pool(
					&vk::CommandPoolCreateInfo::default().queue_family_index(family),
					None,
				)
				.unwrap();

			Ok(Self {
				_entry: entry,
				instance,
				physical,
				device,
				queue,
				pool,
				buffers: vec![],
			})
		}
	}

	fn name(&self) -> String {
		// SAFETY: `physical` belongs to `instance`
		let props = unsafe { self.instance.get_physical_device_properties(self.physical) };
		CStr::from_bytes_until_nul(bytemuck_bytes(&props.device_name))
			.map(|s| s.to_string_lossy().into_owned())
			.unwrap_or_default()
	}

	/// A zeroed storage buffer of `size` bytes with a device address; returns its index.
	fn buffer(&mut self, size: usize) -> usize {
		// SAFETY: as in `new`
		unsafe {
			let info = vk::BufferCreateInfo::default()
				.size(size as u64)
				.usage(vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS);
			let buffer = self.device.create_buffer(&info, None).unwrap();
			let req = self.device.get_buffer_memory_requirements(buffer);
			let props = self
				.instance
				.get_physical_device_memory_properties(self.physical);
			let wanted = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
			let kind = (0..props.memory_type_count)
				.find(|&i| {
					req.memory_type_bits & (1 << i) != 0
						&& props.memory_types[i as usize]
							.property_flags
							.contains(wanted)
				})
				.expect("no host-visible memory");
			let mut flags =
				vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
			let alloc = vk::MemoryAllocateInfo::default()
				.allocation_size(req.size)
				.memory_type_index(kind)
				.push_next(&mut flags);
			let memory = self.device.allocate_memory(&alloc, None).unwrap();
			self.device.bind_buffer_memory(buffer, memory, 0).unwrap();
			let ptr = self
				.device
				.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
				.unwrap() as *mut u8;
			std::ptr::write_bytes(ptr, 0, size);
			let address = self
				.device
				.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer));
			self.buffers.push(Buffer {
				buffer,
				memory,
				ptr,
				size,
				address,
			});
			self.buffers.len() - 1
		}
	}

	/// Runs `entry` of `spirv` once over `groups` workgroups, with `push` as its push constants
	/// and the buffers `bindings` at bindings 0, 1, … of set 0; waits until it is done.
	fn dispatch(
		&self,
		spirv: &[u32],
		entry: &CStr,
		push: &[u8],
		bindings: &[usize],
		groups: [u32; 3],
	) {
		// SAFETY: as in `new`; everything made here is destroyed before returning
		unsafe {
			let d = &self.device;
			let module = d
				.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(spirv), None)
				.unwrap();

			let layout_bindings: Vec<_> = (0..bindings.len() as u32)
				.map(|i| {
					vk::DescriptorSetLayoutBinding::default()
						.binding(i)
						.descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
						.descriptor_count(1)
						.stage_flags(vk::ShaderStageFlags::COMPUTE)
				})
				.collect();
			let set_layout = d
				.create_descriptor_set_layout(
					&vk::DescriptorSetLayoutCreateInfo::default().bindings(&layout_bindings),
					None,
				)
				.unwrap();
			let ranges = [vk::PushConstantRange::default()
				.stage_flags(vk::ShaderStageFlags::COMPUTE)
				.size(push.len().max(4) as u32)];
			let set_layouts = [set_layout];
			let mut layout_info = vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts);
			if !push.is_empty() {
				layout_info = layout_info.push_constant_ranges(&ranges);
			}
			let layout = d.create_pipeline_layout(&layout_info, None).unwrap();

			let stage = vk::PipelineShaderStageCreateInfo::default()
				.stage(vk::ShaderStageFlags::COMPUTE)
				.module(module)
				.name(entry);
			let pipeline = d
				.create_compute_pipelines(
					vk::PipelineCache::null(),
					&[vk::ComputePipelineCreateInfo::default()
						.stage(stage)
						.layout(layout)],
					None,
				)
				.map_err(|(_, e)| e)
				.unwrap()[0];

			let sizes = [vk::DescriptorPoolSize::default()
				.ty(vk::DescriptorType::STORAGE_BUFFER)
				.descriptor_count(bindings.len().max(1) as u32)];
			let pool = d
				.create_descriptor_pool(
					&vk::DescriptorPoolCreateInfo::default()
						.max_sets(1)
						.pool_sizes(&sizes),
					None,
				)
				.unwrap();
			let set = d
				.allocate_descriptor_sets(
					&vk::DescriptorSetAllocateInfo::default()
						.descriptor_pool(pool)
						.set_layouts(&set_layouts),
				)
				.unwrap()[0];
			let infos: Vec<[vk::DescriptorBufferInfo; 1]> = bindings
				.iter()
				.map(|&b| {
					[vk::DescriptorBufferInfo::default()
						.buffer(self.buffers[b].buffer)
						.range(vk::WHOLE_SIZE)]
				})
				.collect();
			let writes: Vec<_> = infos
				.iter()
				.enumerate()
				.map(|(i, info)| {
					vk::WriteDescriptorSet::default()
						.dst_set(set)
						.dst_binding(i as u32)
						.descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
						.buffer_info(info)
				})
				.collect();
			d.update_descriptor_sets(&writes, &[]);

			let cmd = d
				.allocate_command_buffers(
					&vk::CommandBufferAllocateInfo::default()
						.command_pool(self.pool)
						.command_buffer_count(1),
				)
				.unwrap()[0];
			d.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())
				.unwrap();
			d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline);
			if !bindings.is_empty() {
				d.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::COMPUTE, layout, 0, &[set], &[]);
			}
			if !push.is_empty() {
				d.cmd_push_constants(cmd, layout, vk::ShaderStageFlags::COMPUTE, 0, push);
			}
			d.cmd_dispatch(cmd, groups[0], groups[1], groups[2]);
			// Makes the shader's writes visible to the host
			let barrier = vk::MemoryBarrier::default()
				.src_access_mask(vk::AccessFlags::SHADER_WRITE)
				.dst_access_mask(vk::AccessFlags::HOST_READ);
			d.cmd_pipeline_barrier(
				cmd,
				vk::PipelineStageFlags::COMPUTE_SHADER,
				vk::PipelineStageFlags::HOST,
				vk::DependencyFlags::empty(),
				&[barrier],
				&[],
				&[],
			);
			d.end_command_buffer(cmd).unwrap();
			let cmds = [cmd];
			d.queue_submit(
				self.queue,
				&[vk::SubmitInfo::default().command_buffers(&cmds)],
				vk::Fence::null(),
			)
			.unwrap();
			d.queue_wait_idle(self.queue).unwrap();

			d.free_command_buffers(self.pool, &cmds);
			d.destroy_descriptor_pool(pool, None);
			d.destroy_pipeline(pipeline, None);
			d.destroy_pipeline_layout(layout, None);
			d.destroy_descriptor_set_layout(set_layout, None);
			d.destroy_shader_module(module, None);
		}
	}
}

impl Drop for Gpu {
	fn drop(&mut self) {
		// SAFETY: the device is idle; nothing made from it is used after this
		unsafe {
			let _ = self.device.device_wait_idle();
			for b in &self.buffers {
				self.device.unmap_memory(b.memory);
				self.device.destroy_buffer(b.buffer, None);
				self.device.free_memory(b.memory, None);
			}
			self.device.destroy_command_pool(self.pool, None);
			self.device.destroy_device(None);
			self.instance.destroy_instance(None);
		}
	}
}

fn bytemuck_bytes(name: &[std::ffi::c_char]) -> &[u8] {
	// SAFETY: `c_char` and `u8` have the same size and alignment
	unsafe { std::slice::from_raw_parts(name.as_ptr() as *const u8, name.len()) }
}

/// The device to run on, or `None` after noting why the test is skipped.
fn gpu(test: &str) -> Option<Gpu> {
	match Gpu::new() {
		Ok(gpu) => {
			eprintln!("{test}: running on {}", gpu.name());
			Some(gpu)
		}
		Err(why) => {
			eprintln!("{test}: skipped, {why}");
			None
		}
	}
}

/// The bytes of a push constant block built from 32-bit words and 64-bit addresses in order.
#[derive(Default)]
struct Push(Vec<u8>);

impl Push {
	fn u64(mut self, v: u64) -> Self {
		self.0.extend_from_slice(&v.to_le_bytes());
		self
	}

	fn u32(mut self, v: u32) -> Self {
		self.0.extend_from_slice(&v.to_le_bytes());
		self
	}

	fn f32(mut self, v: f32) -> Self {
		self.0.extend_from_slice(&v.to_le_bytes());
		self
	}
}


#[test]
fn run_luminance_average() {
	at_every_level(luminance_average);
}

fn luminance_average(level: &str) {
	let Some(mut gpu) = gpu("run_luminance_average") else {
		return;
	};
	let spirv = compile(
		"luminance_avg",
		level,
		include_str!("../../../tests/shaders/luminance_avg.qw"),
	);

	// `ExposureState`: 256 bins, then the adapted luminance, the exposure, `initialized` and a pad
	let state = gpu.buffer(256 * 4 + 16);
	let mut bins = [0u32; 256];
	bins[0] = 100;
	bins[128] = 300;
	bins[200] = 100;
	gpu.buffers[state].write(0, &bins);
	gpu.buffers[state].write(256 * 4, &[7.0f32, 7.0]);

	let (min_log_lum, max_log_lum) = (-8.0f32, 8.0f32);
	let push = Push::default()
		.u64(gpu.buffers[state].address)
		.u32(0)
		.u32(500)
		.f32(min_log_lum)
		.f32(max_log_lum)
		.f32(1.0)
		.f32(1.0)
		.f32(0.0)
		.f32(0.0)
		.f32(0.0)
		.f32(0.0);
	gpu.dispatch(&spirv, c"average_main", &push.0, &[], [1, 1, 1]);

	// The same computation on the host
	let lit = (500 - 100) as f32;
	let avg_bin = (128.0 * 300.0 + 200.0 * 100.0) / lit;
	let target = ((avg_bin - 1.0) / 254.0 * 22.0 - 10.0).clamp(min_log_lum, max_log_lum);
	let exposure = 0.18 / target.exp2();

	let out = &gpu.buffers[state];
	assert!(
		out.read::<u32>(0, 256).iter().all(|&b| b == 0),
		"the histogram is cleared"
	);
	let [adapted, got_exposure]: [f32; 2] = out.read::<f32>(256 * 4, 2).try_into().unwrap();
	assert!(
		(adapted - target).abs() < 1e-4,
		"adapted {adapted}, expected {target}"
	);
	assert!(
		(got_exposure - exposure).abs() < 1e-4 * exposure,
		"exposure {got_exposure}, expected {exposure}"
	);
	assert_eq!(out.read::<u32>(256 * 4 + 8, 1)[0], 1, "initialized");
}

#[test]
fn run_compute_extras() {
	at_every_level(compute_extras);
}

fn compute_extras(level: &str) {
	let Some(mut gpu) = gpu("run_compute_extras") else {
		return;
	};
	let spirv = compile(
		"compute_extras",
		level,
		r#"
use core::gpu::*;

![workgroup] var partial: [u32; 64];

// Each workgroup sums its 64 values in workgroup memory; the sums, the maximum and the count
// are gathered with atomics, and the sum once more with subgroup additions.
![compute(64)]
pub fun main(
	![builtin: local_invocation_index] li: u32,
	![builtin: global_invocation_id] gid: uvec3,
	![group = 0, binding = 0] data: &uniq [u32],
	![group = 0, binding = 1] out: &uniq [u32],
) {
	let v = data[gid.x as usize];
	partial[li as usize] = v;
	barrier();
	var stride: u32 = 32;
	while stride > 0 {
		if li < stride {
			partial[li as usize] = partial[li as usize] + partial[(li + stride) as usize];
		}
		barrier();
		stride = stride >> 1;
	}
	if li == 0 {
		out[0].atomic_add(partial[0]);
	}
	out[1].atomic_max(v);
	let sum = v.subgroup_add();
	if subgroup_elect() {
		out[2].atomic_add(sum);
	}
	out[3].atomic_add(1);
}
"#,
	);

	let n = 256usize;
	let values: Vec<u32> = (0..n as u32).map(|i| (i * 7919) % 1000).collect();
	let data = gpu.buffer(n * 4);
	let out = gpu.buffer(16);
	gpu.buffers[data].write(0, &values);
	gpu.dispatch(&spirv, c"main", &[], &[data, out], [(n / 64) as u32, 1, 1]);

	let sum: u32 = values.iter().sum();
	let max = *values.iter().max().unwrap();
	assert_eq!(
		gpu.buffers[out].read::<u32>(0, 4),
		vec![sum, max, sum, n as u32]
	);
}

#[test]
fn run_nested_variants() {
	at_every_level(nested_variants);
}

fn nested_variants(level: &str) {
	let Some(mut gpu) = gpu("run_nested_variants") else {
		return;
	};
	let spirv = compile(
		"nested_variants",
		level,
		r#"
use core::gpu::*;
use core::option::*;
variant T { A(bool, u32), B }
fun pick(n: u32) -> ??u32 { if n == 0 { Option::<?u32>::None } else { if n == 1 { Option::<?u32>::Some(Option::<u32>::None) } else { Option::<?u32>::Some(Option::<u32>::Some(n)) } } }
fun t(n: u32) -> T { if n == 0 { T::B } else { T::A(n == 1, n) } }
![compute(1)]
pub fun main(![builtin: global_invocation_id] gid: uvec3, ![group = 0, binding = 0] out: &uniq [u32]) {
	let a = match pick(gid.x) { Some(Some(n)) => n, Some(None) => 100, None => 200 };
	let b = match t(gid.x) { A(true, n) => n, A(false, n) => n + 10, B => 300 };
	out[gid.x as usize] = a + b;
}
"#,
	);

	let out = gpu.buffer(16);
	gpu.dispatch(&spirv, c"main", &[], &[out], [4, 1, 1]);
	assert_eq!(gpu.buffers[out].read::<u32>(0, 4), vec![500, 101, 14, 16]);
}

/// Conditions that can fail in several places leave a loop, which a shader has to have in order.
#[test]
fn run_let_conditions() {
	at_every_level(let_conditions);
}

fn let_conditions(level: &str) {
	let Some(mut gpu) = gpu("run_let_conditions") else {
		return;
	};
	let spirv = compile(
		"let_conditions",
		level,
		r#"
use core::gpu::*;
struct Ray { at: f32; hit: ?u32; }
fun find(n: u32) -> ?u32 { if n > 1 { n * 2 } }
fun grow(r: &uniq Ray) { if let Ray { hit: Some(h), .. } = r { h.^ += 1; } }
fun pick(n: u32) -> u32 {
	if let Some(a) = find(n) && a > 4 && let Some(b) = find(a - 5) { a + b } else { 100 + n }
}
fun kind(n: ?u32) -> u32 {
	match n { Some(1 | 2) => 1, Some(k) if k > 5 => k, Some(3..=5) => 3, Some(_) => 9, None => 7 }
}
fun sum(n: u32) -> u32 {
	var left = n;
	var sum = 0_u32;
	while let Some(a) = find(left) {
		left -= 1;
		if let Some(b) = find(left) && b == 4 { continue; } else if a > 9 { break; }
		sum += a;
	}
	sum
}
fun early(n: u32) -> u32 { let Some(a) = find(n) else { ret 50; }; a + (find(0) else 1) }
![compute(1)]
pub fun main(![builtin: global_invocation_id] gid: uvec3, ![group = 0, binding = 0] out: &uniq [u32]) {
	let n = gid.x;
	var ray = Ray { at: 1.0, hit: find(n) };
	grow(ray.&uniq);
	let at = n as usize * 5;
	out[at] = pick(n);
	out[at + 1] = kind(if n > 0 { n });
	out[at + 2] = sum(n);
	out[at + 3] = early(n);
	out[at + 4] = ray.hit else 0;
}
"#,
	);

	let out = gpu.buffer(4 * 5 * 8);
	gpu.dispatch(&spirv, c"main", &[], &[out], [8, 1, 1]);
	let find = |n: u32| (n > 1).then_some(n * 2);
	let mut want = vec![];
	for n in 0..8 {
		want.push(match find(n) {
			Some(a) if a > 4 && find(a - 5).is_some() => a + (a - 5) * 2,
			_ => 100 + n,
		});
		want.push([7, 1, 1, 3, 3, 3, 6, 7][n as usize]);
		let (mut left, mut sum) = (n, 0);
		while let Some(a) = find(left) {
			left -= 1;
			if find(left) == Some(4) {
				continue;
			} else if a > 9 {
				break;
			}
			sum += a;
		}
		want.push(sum);
		want.push(find(n).map_or(50, |a| a + 1));
		want.push(find(n).map_or(0, |a| a + 1));
	}
	assert_eq!(gpu.buffers[out].read::<u32>(0, 40), want);
}

#[test]
fn run_float_methods() {
	at_every_level(float_methods);
}

fn float_methods(level: &str) {
	let Some(mut gpu) = gpu("run_float_methods") else {
		return;
	};
	let spirv = compile(
		"float_methods",
		level,
		r#"
use core::gpu::*;
![compute(1)]
pub fun main(![builtin: global_invocation_id] gid: uvec3, ![group = 0, binding = 0] out: &uniq [f32]) {
	let x = gid.x as f32 * 0.35 - 0.9;
	let at = gid.x as usize * 14;
	out[at] = x.tan();
	out[at + 1] = x.atan();
	out[at + 2] = x.atan2(-0.5);
	out[at + 3] = x.asin();
	out[at + 4] = x.acos();
	out[at + 5] = (x + 2.0).pow(1.7);
	out[at + 6] = x.exp();
	out[at + 7] = (x + 2.0).log();
	out[at + 8] = (x + 2.0).log10();
	out[at + 9] = (x * 3.0).round();
	out[at + 10] = (x * 3.0).trunc();
	out[at + 11] = x.fract();
	out[at + 12] = x.rem_euclid(0.4);
	out[at + 13] = x.lerp(f32::PI, 0.25) + x.signum();
}
"#,
	);

	let out = gpu.buffer(4 * 14 * 6);
	gpu.dispatch(&spirv, c"main", &[], &[out], [6, 1, 1]);
	let got = gpu.buffers[out].read::<f32>(0, 14 * 6);
	for n in 0..6 {
		let x = n as f32 * 0.35 - 0.9;
		let want = [
			x.tan(),
			x.atan(),
			x.atan2(-0.5),
			x.asin(),
			x.acos(),
			(x + 2.0).powf(1.7),
			x.exp(),
			(x + 2.0).ln(),
			(x + 2.0).log10(),
			(x * 3.0).round(),
			(x * 3.0).trunc(),
			x - x.floor(),
			x.rem_euclid(0.4),
			x + (std::f32::consts::PI - x) * 0.25 + x.signum(),
		];
		for (i, want) in want.into_iter().enumerate() {
			let got = got[n * 14 + i];
			assert!((got - want).abs() < 2e-3, "{i} of {x}: {got}, not {want}");
		}
	}
}

#[test]
fn run_matrix_through_a_buffer_pointer() {
	at_every_level(matrix_through_a_buffer_pointer);
}

fn matrix_through_a_buffer_pointer(level: &str) {
	let Some(mut gpu) = gpu("run_matrix_through_a_buffer_pointer") else {
		return;
	};
	let spirv = compile(
		"matrix_pointer",
		level,
		r#"
use core::gpu::*;

![layout: scalar]
pub struct Push { pub from: BufPtr<mat4>; pub to: BufPtr<mat4>; pub pair: BufPtr<[mat4; 2]>; }

![compute(1)]
pub fun main(![push_constant] pc: Push) {
	let from = pc.from;
	var to = pc.to;
	var pair = pc.pair;
	let m = from.^;
	to.^ = mat4::new(m.c3, m.c2, m.c1, m.c0);
	pair.^ = [m, m];
}
"#,
	);
	let [from, to, pair] = [64, 64, 128].map(|size| gpu.buffer(size));
	let columns: Vec<f32> = (0..16).map(|i| i as f32).collect();
	gpu.buffers[from].write(0, &columns);
	let push = Push::default()
		.u64(gpu.buffers[from].address)
		.u64(gpu.buffers[to].address)
		.u64(gpu.buffers[pair].address);
	gpu.dispatch(&spirv, c"main", &push.0, &[], [1, 1, 1]);

	let reversed: Vec<f32> = columns.chunks(4).rev().flatten().copied().collect();
	assert_eq!(gpu.buffers[to].read::<f32>(0, 16), reversed);
	assert_eq!(
		gpu.buffers[pair].read::<f32>(0, 32),
		[&columns[..], &columns[..]].concat()
	);
}

/// A method is made for each layout of the memory `self` is in, and what it returns has it too.
#[test]
fn run_one_type_in_two_layouts() {
	at_every_level(one_type_in_two_layouts);
}

fn one_type_in_two_layouts(level: &str) {
	let Some(mut gpu) = gpu("run_one_type_in_two_layouts") else {
		return;
	};
	let spirv = compile(
		"two_layouts",
		level,
		r#"
use core::gpu::*;

![derive(Copy)]
pub struct Inner { pub a: f32; pub b: vec3; }
impl Inner {
	pub fun sum(&self) -> f32 { self.a + self.b.x * 10.0 + self.b.z * 100.0 }
	pub fun side(&self) -> &vec3 { self.b.& }
	pub fun double(&uniq self) { self.b.y = self.b.y * 2.0; }
}
pub fun last(all: &[Inner; 2]) -> &Inner { all[1].& }

![layout: scalar]
pub struct Tight { pub n: f32; pub i: Inner; pub all: [Inner; 2]; pub after: f32; }
![layout: std430]
pub struct Loose { pub n: f32; pub i: Inner; pub all: [Inner; 2]; pub after: f32; }

![layout: scalar]
pub struct Push { pub tight: BufPtr<Tight>; pub loose: BufPtr<Loose>; pub out: BufPtr<[f32]>; }

![compute(1)]
pub fun main(![push_constant] pc: Push) {
	var out = pc.out;
	var tight = pc.tight;
	var loose = pc.loose;
	out[0] = tight.i.sum();
	out[1] = loose.i.sum();
	out[2] = tight.i.side().y;
	out[3] = loose.i.side().y;
	out[4] = last(tight.all.&).sum();
	out[5] = last(loose.all.&).sum();
	out[6] = tight.after;
	out[7] = loose.after;
	tight.i.double();
	loose.i.double();
}
"#,
	);
	let out = gpu.buffer(32);
	let tight = gpu.buffer(56);
	let loose = gpu.buffer(144);
	let numbers = |from: f32| [from, from + 1.0, from + 2.0, from + 3.0];
	gpu.buffers[tight].write(0, &[0.5f32]);
	gpu.buffers[loose].write(0, &[0.5f32]);
	for (nth, from) in [1.0, 5.0, 9.0].into_iter().enumerate() {
		let [a, b @ ..] = numbers(from);
		gpu.buffers[tight].write(4 + nth * 16, &[a]);
		gpu.buffers[tight].write(8 + nth * 16, &b);
		gpu.buffers[loose].write(16 + nth * 32, &[a]);
		gpu.buffers[loose].write(32 + nth * 32, &b);
	}
	gpu.buffers[tight].write(52, &[7.0f32]);
	gpu.buffers[loose].write(112, &[7.0f32]);

	let push = Push::default()
		.u64(gpu.buffers[tight].address)
		.u64(gpu.buffers[loose].address)
		.u64(gpu.buffers[out].address);
	gpu.dispatch(&spirv, c"main", &push.0, &[], [1, 1, 1]);
	assert_eq!(
		gpu.buffers[out].read::<f32>(0, 8),
		[421.0, 421.0, 3.0, 3.0, 1309.0, 1309.0, 7.0, 7.0]
	);
	assert_eq!(gpu.buffers[tight].read::<f32>(12, 1), [6.0]);
	assert_eq!(gpu.buffers[loose].read::<f32>(36, 1), [6.0]);
}

#[test]
fn run_columns_of_a_row_major_matrix() {
	at_every_level(columns_of_a_row_major_matrix);
}

fn columns_of_a_row_major_matrix(level: &str) {
	let Some(mut gpu) = gpu("run_columns_of_a_row_major_matrix") else {
		return;
	};
	let spirv = compile(
		"row_major",
		level,
		r#"
use core::gpu::*;

![layout: scalar, matrix: row_major]
pub struct Rows { pub m: mat3; }
![layout: scalar]
pub struct Push { pub rows: BufPtr<Rows>; pub out: BufPtr<[f32]>; }

![compute(1)]
pub fun main(![push_constant] pc: Push) {
	var out = pc.out;
	var rows = pc.rows;
	out[0] = rows.m.c1.x;
	out[1] = rows.m.c1.y;
	out[2] = rows.m.c2.dot(vec3::new(1.0, 0.0, 0.0));
	rows.^.m.c0.y = 50.0;
	rows.^.m.c2 = vec3::new(60.0, 61.0, 62.0);
}
"#,
	);
	let rows = gpu.buffer(36);
	let out = gpu.buffer(12);
	let numbers: Vec<f32> = (0..9).map(|n| n as f32).collect();
	gpu.buffers[rows].write(0, &numbers);
	let push = Push::default()
		.u64(gpu.buffers[rows].address)
		.u64(gpu.buffers[out].address);
	gpu.dispatch(&spirv, c"main", &push.0, &[], [1, 1, 1]);
	assert_eq!(gpu.buffers[out].read::<f32>(0, 3), [1.0, 4.0, 2.0]);
	assert_eq!(
		gpu.buffers[rows].read::<f32>(0, 9),
		[0.0, 1.0, 60.0, 50.0, 4.0, 61.0, 6.0, 7.0, 62.0]
	);
}

#[test]
fn run_ways_through_a_shader() {
	at_every_level(ways_through_a_shader);
}

/// Loops that are left from the inside, early returns, enums, parts of variables and calls: `walk` here
/// has to give what the shader does.
fn ways_through_a_shader(level: &str) {
	let Some(mut gpu) = gpu("ways_through_a_shader") else {
		return;
	};
	let spirv = compile(
		"ways_through_a_shader",
		level,
		r#"
use core::gpu::*;

variant Step { Stop, Go(u32), Turn(u32, bool) }

struct Walker { pub at: uvec3; pub seen: [u32; 4]; }

impl Walker {
	fun go(&uniq self, n: u32) { self.at.x = self.at.x + n; self.seen[1] = self.seen[1] + 1; }
	fun turn(&uniq self, by: u32) -> u32 {
		if by > 6 { ret 0; }
		let old = self.at;
		self.at.x = old.y + by;
		self.at.y = old.x;
		self.seen[2] = self.seen[2] + old.y;
		self.at.x
	}
}

fun next(n: u32) -> Step {
	if n % 7 == 3 { ret Step::Stop; }
	if n % 3 == 0 { ret Step::Turn(n % 5, n % 2 == 0); }
	Step::Go(n % 4)
}

fun first_over(data: &:3 [u32], limit: u32) -> u32 {
	var i = 0;
	while i < data.len() {
		var j = 0;
		while j < 3 {
			if data[i] * (j + 1) > limit { ret i as u32 * 10 + j; }
			if data[i] == 5 { break; }
			j += 1;
		}
		i += 1;
	}
	99
}

![compute(1)]
pub fun walk(
	![builtin: global_invocation_id] gid: uvec3,
	![group = 0, binding = 0] data: &[u32],
	![group = 0, binding = 1] out: &uniq [u32],
) {
	var w = Walker { at: uvec3::new(gid.x, 1, 2), seen: [0; 4] };
	var n = data[gid.x as usize];
	for round in 0..20 {
		if round == 4 { continue; }
		match next(n + round) {
			Stop => { if w.at.x > 9 { break; } n += 2; },
			Go(by) => { w.go(by); },
			Turn(by, twice) => {
				let to = w.turn(by);
				if twice { w.go(to % 3); }
			},
		}
		w.at.z = w.at.z ^ (w.at.x * 3 + round);
	}
	w.seen[3] = first_over(data, w.at.x);
	let i = gid.x as usize * 4;
	out[i] = w.at.x;
	out[i + 1] = w.at.y * 100 + w.at.z;
	out[i + 2] = w.seen[0] + w.seen[1] * 10 + w.seen[2] * 1000;
	out[i + 3] = w.seen[3];
}
"#,
	);

	let data: Vec<u32> = (0..16).map(|i| (i * 7 + 3) % 11).collect();
	let input = gpu.buffer(64);
	let output = gpu.buffer(256);
	gpu.buffers[input].write(0, &data);
	gpu.dispatch(&spirv, c"walk", &[], &[input, output], [16, 1, 1]);

	let mut want = vec![];
	for x in 0..16u32 {
		let (mut at, mut seen) = ([x, 1, 2], [0u32; 4]);
		let mut n = data[x as usize];
		for round in (0..20).filter(|&round| round != 4) {
			let it = n + round;
			if it % 7 == 3 {
				if at[0] > 9 {
					break;
				}
				n += 2;
			} else if it.is_multiple_of(3) {
				let by = it % 5;
				(at[0], at[1]) = (at[1] + by, at[0]);
				seen[2] += at[0] - by;
				if it.is_multiple_of(2) {
					at[0] += at[0] % 3;
					seen[1] += 1;
				}
			} else {
				at[0] += it % 4;
				seen[1] += 1;
			}
			at[2] ^= at[0] * 3 + round;
		}
		let first = |limit: u32| {
			for (i, &val) in (0..).zip(&data) {
				for j in 0..if val == 5 { 1 } else { 3 } {
					if val * (j + 1) > limit {
						return i * 10 + j;
					}
				}
			}
			99
		};
		want.extend([at[0], at[1] * 100 + at[2], seen[1] * 10 + seen[2] * 1000, first(at[0])]);
	}
	assert_eq!(gpu.buffers[output].read::<u32>(0, 64), want, "at {level}");
}
