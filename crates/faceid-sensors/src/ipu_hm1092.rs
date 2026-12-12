//! Pure-Rust Linux V4L2 MMAP capture for Himax HM1092 10-bit raw IR (`/dev/video32`)
//! and DIOO5644 active IR pulse trigger (`/sys/bus/i2c/devices/i2c-DIOO5644:00/pulse`).

use std::ffi::{c_int, c_ulong, c_void};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

pub const IR_WIDTH: usize = 1296;
pub const IR_HEIGHT: usize = 736;
pub const OUT_WIDTH: usize = 648;
pub const OUT_HEIGHT: usize = 368;
const PULSE_NODE: &str = "/sys/bus/i2c/devices/i2c-DIOO5644:00/pulse";

// Linux x86_64 V4L2 ioctl numbers
const VIDIOC_S_FMT: c_ulong = 0xC0D05605;
const VIDIOC_REQBUFS: c_ulong = 0xC0145608;
const VIDIOC_QUERYBUF: c_ulong = 0xC0585609;
const VIDIOC_QBUF: c_ulong = 0xC058560F;
const VIDIOC_DQBUF: c_ulong = 0xC0585611;
const VIDIOC_STREAMON: c_ulong = 0x40045612;
const VIDIOC_STREAMOFF: c_ulong = 0x40045613;

const V4L2_BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
const V4L2_MEMORY_MMAP: u32 = 1;
const V4L2_PIX_FMT_SGRBG10: u32 = u32::from_le_bytes(*b"BA10");

const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
const POLLIN: i16 = 0x001;

#[repr(C)]
struct V4l2PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    priv_: u32,
    flags: u32,
    ycbcr_enc: u32,
    quantization: u32,
    xfer_func: u32,
}

#[repr(C)]
struct V4l2Format {
    type_: u32,
    _pad: u32,
    fmt: [u8; 200],
}

#[repr(C)]
struct V4l2RequestBuffers {
    count: u32,
    type_: u32,
    memory: u32,
    capabilities: u32,
    flags: u8,
    reserved: [u8; 3],
}

#[repr(C)]
struct V4l2Timeval {
    tv_sec: i64,
    tv_usec: i64,
}

#[repr(C)]
struct V4l2Timecode {
    type_: u32,
    flags: u32,
    frames: u8,
    seconds: u8,
    minutes: u8,
    hours: u8,
    userbits: [u8; 4],
}

#[repr(C)]
struct V4l2Buffer {
    index: u32,
    type_: u32,
    bytesused: u32,
    flags: u32,
    field: u32,
    _pad0: u32,
    timestamp: V4l2Timeval,
    timecode: V4l2Timecode,
    sequence: u32,
    memory: u32,
    m_offset: u64,
    length: u32,
    reserved2: u32,
    request_fd: i32,
    _pad1: u32,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, length: usize) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
}

struct MmapBuf {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for MmapBuf {}

pub struct Hm1092IrCamera {
    file: File,
    bufs: Vec<MmapBuf>,
    stride: usize,
    streaming: bool,
    has_pulse: bool,
    last_pulse: Option<Instant>,
}

fn run_cmd(prog: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(prog)
        .args(args)
        .env("PATH", "/usr/bin:/usr/local/bin")
        .env("LANG", "C.UTF-8")
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn configure_hm1092_pipeline() -> Result<String, String> {
    let mut video_node = None;
    for idx in 0..4 {
        let mdev = format!("/dev/media{idx}");
        if !Path::new(&mdev).exists() {
            continue;
        }
        let topo = match run_cmd("/usr/bin/media-ctl", &["-d", &mdev, "-p"]) {
            Some(t) => t,
            None => continue,
        };
        if !topo.contains("hm1092 ") {
            continue;
        }
        // Extract sensor entity name (e.g. "hm1092 1-0024")
        let sensor_ent = topo
            .lines()
            .find_map(|line| {
                let p = line.find("hm1092 ")?;
                let rest = &line[p..];
                let end = rest.find(" (")?;
                Some(rest[..end].to_string())
            })
            .ok_or("failed to parse hm1092 entity")?;

        // Extract subdev node from sensor entity block (match ": hm1092 ... (" specifically)
        let sensor_header = format!(": {sensor_ent} (");
        let sensor_block_pos = topo.find(&sensor_header).ok_or("hm1092 entity block not found")?;
        let sensor_block = &topo[sensor_block_pos..];
        let sensor_end = sensor_block[1..].find("\n- entity").map(|x| x + 1).unwrap_or(sensor_block.len());
        let sensor_sec = &sensor_block[..sensor_end];

        let subdev = sensor_sec.lines().find_map(|l| {
            let p = l.find("device node name ")?;
            Some(l[p + 17..].trim().to_string())
        });
        let csi_ent = sensor_sec
            .lines()
            .find_map(|l| {
                let p = l.find("-> \"")?;
                let rest = &l[p + 4..];
                let end = rest.find('"')?;
                Some(rest[..end].to_string())
            })
            .ok_or("failed to parse CSI2 entity")?;

        // Find Capture entity downstream of CSI2
        let csi_header = format!(": {csi_ent} (");
        let csi_pos = topo.find(&csi_header).ok_or("CSI2 entity block not found")?;
        let csi_block = &topo[csi_pos..];
        let csi_end = csi_block[1..].find("\n- entity").map(|x| x + 1).unwrap_or(csi_block.len());
        let cap_ent = csi_block[..csi_end]
            .lines()
            .find_map(|l| {
                let p = l.find("-> \"")?;
                let rest = &l[p + 4..];
                let end = rest.find('"')?;
                let name = &rest[..end];
                if name.contains("Capture ") { Some(name.to_string()) } else { None }
            })
            .ok_or("Capture entity not found")?;

        let cap_header = format!(": {cap_ent} (");
        let cap_pos = topo.find(&cap_header).ok_or("Capture block not found")?;
        let cap_block = &topo[cap_pos..];
        let cap_end = cap_block[1..].find("\n- entity").map(|x| x + 1).unwrap_or(cap_block.len());
        let node = cap_block[..cap_end]
            .lines()
            .find_map(|l| {
                let p = l.find("device node name ")?;
                Some(l[p + 17..].trim().to_string())
            })
            .ok_or("video node not found")?;

        let link = format!("\"{csi_ent}\":1 -> \"{cap_ent}\":0 [1]");
        let _ = run_cmd("/usr/bin/media-ctl", &["-d", &mdev, "-l", &link]);
        for target in [
            format!("\"{sensor_ent}\":0"),
            format!("\"{csi_ent}\":0"),
            format!("\"{csi_ent}\":1"),
        ] {
            let fmt = format!("{target} [fmt:SGRBG10_1X10/{IR_WIDTH}x{IR_HEIGHT}]");
            let _ = run_cmd("/usr/bin/media-ctl", &["-d", &mdev, "-V", &fmt]);
        }
        if let Some(sd) = subdev {
            let _ = run_cmd(
                "/usr/bin/v4l2-ctl",
                &["-d", &sd, "--set-ctrl=exposure=796,analogue_gain=240"],
            );
        }
        video_node = Some(node);
        break;
    }
    video_node.ok_or_else(|| "HM1092 IR sensor not found".to_string())
}

impl Hm1092IrCamera {
    pub fn open() -> Result<Self, String> {
        let node = configure_hm1092_pipeline()?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&node)
            .map_err(|e| format!("cannot open {node}: {e}"))?;
        let fd = file.as_raw_fd();

        // Set 1296x736 BA10 format
        let mut fmt = V4l2Format {
            type_: V4L2_BUF_TYPE_VIDEO_CAPTURE,
            _pad: 0,
            fmt: [0u8; 200],
        };
        unsafe {
            let pix = fmt.fmt.as_mut_ptr() as *mut V4l2PixFormat;
            (*pix).width = IR_WIDTH as u32;
            (*pix).height = IR_HEIGHT as u32;
            (*pix).pixelformat = V4L2_PIX_FMT_SGRBG10;
            if ioctl(fd, VIDIOC_S_FMT, &mut fmt) < 0 {
                return Err("VIDIOC_S_FMT failed".to_string());
            }
        }
        let stride = unsafe { (*(fmt.fmt.as_ptr() as *const V4l2PixFormat)).bytesperline as usize };
        if stride < IR_WIDTH * 2 {
            return Err(format!("unexpected V4L2 stride {stride}"));
        }

        // Request 4 MMAP buffers
        let mut req = V4l2RequestBuffers {
            count: 4,
            type_: V4L2_BUF_TYPE_VIDEO_CAPTURE,
            memory: V4L2_MEMORY_MMAP,
            capabilities: 0,
            flags: 0,
            reserved: [0; 3],
        };
        if unsafe { ioctl(fd, VIDIOC_REQBUFS, &mut req) } < 0 || req.count == 0 {
            return Err("VIDIOC_REQBUFS failed".to_string());
        }

        let mut bufs = Vec::new();
        for idx in 0..req.count {
            let mut b: V4l2Buffer = unsafe { std::mem::zeroed() };
            b.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            b.memory = V4L2_MEMORY_MMAP;
            b.index = idx;
            if unsafe { ioctl(fd, VIDIOC_QUERYBUF, &mut b) } < 0 {
                return Err("VIDIOC_QUERYBUF failed".to_string());
            }
            let ptr = unsafe {
                mmap(
                    std::ptr::null_mut(),
                    b.length as usize,
                    PROT_READ | PROT_WRITE,
                    MAP_SHARED,
                    fd,
                    b.m_offset as i64,
                )
            };
            if ptr == (-1isize as *mut c_void) {
                return Err("mmap V4L2 buffer failed".to_string());
            }
            bufs.push(MmapBuf {
                ptr: ptr as *mut u8,
                len: b.length as usize,
            });
            if unsafe { ioctl(fd, VIDIOC_QBUF, &mut b) } < 0 {
                return Err("VIDIOC_QBUF failed".to_string());
            }
        }

        let mut btype = V4L2_BUF_TYPE_VIDEO_CAPTURE;
        if unsafe { ioctl(fd, VIDIOC_STREAMON, &mut btype) } < 0 {
            return Err("VIDIOC_STREAMON failed".to_string());
        }

        let has_pulse = Path::new(PULSE_NODE).exists();
        Ok(Self {
            file,
            bufs,
            stride,
            streaming: true,
            has_pulse,
            last_pulse: None,
        })
    }

    pub fn has_illuminator(&self) -> bool {
        self.has_pulse
    }

    pub fn trigger_pulse_if_ready(&mut self) -> bool {
        if !self.has_pulse {
            return false;
        }
        if let Some(prev) = self.last_pulse {
            if prev.elapsed() < Duration::from_millis(1050) {
                return false;
            }
        }
        if std::fs::write(PULSE_NODE, b"1\n").is_ok() {
            self.last_pulse = Some(Instant::now());
            return true;
        }
        false
    }

    /// Capture one frame and convert to mirrored 648x368 RGB u8 + return dynamic range `span`.
    pub fn read_rgb_frame(&mut self, timeout_ms: i32) -> Option<(Vec<u8>, f32, Instant)> {
        let fd = self.file.as_raw_fd();
        let mut pfd = PollFd { fd, events: POLLIN, revents: 0 };
        let prc = unsafe { poll(&mut pfd, 1, timeout_ms) };
        if prc <= 0 {
            return None;
        }

        let mut b: V4l2Buffer = unsafe { std::mem::zeroed() };
        b.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
        b.memory = V4L2_MEMORY_MMAP;
        if unsafe { ioctl(fd, VIDIOC_DQBUF, &mut b) } < 0 {
            return None;
        }
        let ts = Instant::now();
        let idx = b.index as usize;
        if idx >= self.bufs.len() {
            return None;
        }

        let slice = unsafe { std::slice::from_raw_parts(self.bufs[idx].ptr, self.bufs[idx].len) };
        let (rgb, span) = decode_ba10_to_mirrored_rgb(slice, self.stride);

        let _ = unsafe { ioctl(fd, VIDIOC_QBUF, &mut b) };
        Some((rgb, span, ts))
    }
}

impl Drop for Hm1092IrCamera {
    fn drop(&mut self) {
        if self.streaming {
            let mut btype = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            let _ = unsafe { ioctl(self.file.as_raw_fd(), VIDIOC_STREAMOFF, &mut btype) };
            self.streaming = false;
        }
        for b in &self.bufs {
            let _ = unsafe { munmap(b.ptr as *mut c_void, b.len) };
        }
    }
}

/// Fast pure-Rust 10-bit RAW -> 2x2 area downsample (648x368) + 0.5..99.5% stretch + horizontal mirror.
fn decode_ba10_to_mirrored_rgb(buf: &[u8], stride: usize) -> (Vec<u8>, f32) {
    let mut hist = [0u32; 1024];
    let mut down = vec![0u16; OUT_WIDTH * OUT_HEIGHT];

    for oy in 0..OUT_HEIGHT {
        let r0 = (oy * 2) * stride;
        let r1 = (oy * 2 + 1) * stride;
        if r1 + IR_WIDTH * 2 > buf.len() {
            break;
        }
        for ox in 0..OUT_WIDTH {
            let c0 = ox * 4;
            let p00 = u16::from_le_bytes([buf[r0 + c0], buf[r0 + c0 + 1]]) & 0x3FF;
            let p01 = u16::from_le_bytes([buf[r0 + c0 + 2], buf[r0 + c0 + 3]]) & 0x3FF;
            let p10 = u16::from_le_bytes([buf[r1 + c0], buf[r1 + c0 + 1]]) & 0x3FF;
            let p11 = u16::from_le_bytes([buf[r1 + c0 + 2], buf[r1 + c0 + 3]]) & 0x3FF;
            let avg = ((p00 as u32 + p01 as u32 + p10 as u32 + p11 as u32) >> 2) as u16;
            hist[avg as usize] += 1;
            // Mirror horizontally
            down[oy * OUT_WIDTH + (OUT_WIDTH - 1 - ox)] = avg;
        }
    }

    let total = (OUT_WIDTH * OUT_HEIGHT) as u32;
    let lo_target = total / 200;       // 0.5%
    let hi_target = total - lo_target; // 99.5%
    let mut acc = 0u32;
    let mut lo = 0u16;
    let mut hi = 1023u16;
    let mut found_lo = false;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if !found_lo && acc >= lo_target {
            lo = val as u16;
            found_lo = true;
        }
        if acc >= hi_target {
            hi = val as u16;
            break;
        }
    }

    let span = ((hi as f32) - (lo as f32)).max(8.0);
    let mut rgb = vec![0u8; OUT_WIDTH * OUT_HEIGHT * 3];
    for (i, &v) in down.iter().enumerate() {
        let g = (((v as f32 - lo as f32) * 255.0 / span).clamp(0.0, 255.0)) as u8;
        let p = i * 3;
        rgb[p] = g;
        rgb[p + 1] = g;
        rgb[p + 2] = g;
    }
    (rgb, span)
}
