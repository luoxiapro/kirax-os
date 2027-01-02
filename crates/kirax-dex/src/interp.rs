//! 寄存器虚拟机解释器（DEX 字节码执行引擎）。
//!
//! 支持（MVP，真实可执行）：
//! - 常量加载（const/4、const/16、const、const/high16、const-wide 系、const-string）、move 全系
//! - 整数算术/逻辑/移位（二进制、/2addr、/lit8、/lit16）、一元 neg/not、int-to-* 转换
//! - 分支（goto 全系、if-test、if-testz）、cmp-long
//! - 方法调用（static/direct/virtual/interface + /range，递归）、返回全系、move-result
//! - 对象句柄模型 + 实例字段（iget/iput）与静态字段（sget/sput）
//! - new-instance、monitor(no-op)；throw 终止并报错；Native 桩（Math.abs/max/min）
//! - 数组：new-array、array-length、aget/aput 全系（含 wide 与 boolean/byte/char/short 语义）
//! - packed-switch / sparse-switch（payload 按 code unit 定位）
//! - try/catch（code_tries + catch-all / 带类型处理器）、move-exception、throw
//! - 最小 java.lang 桩：StringBuilder（append/toString/length）、String（length/charAt/equals）、
//!   Integer（parseInt/toString/valueOf/intValue）、Object/Throwable.<init>
//! - 实例调用带 receiver（this 占第一个入参寄存器）、Activity 生命周期入口 launch_activity
//!
//! 未实现（报明确错误）：filled-new-array、fill-array-data、异常表（tries）、浮点运算、
//! 真实多态分派（virtual 按 method_idx 静态解析）、const-class、instance-of。

use crate::dex::{code_insns, code_tries, type_short, DexFile, Method};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpErr {
    UnsupportedOp(u8),
    RegOutOfBounds,
    NoSuchMethod,
    StackOverflow,
    BadInvoke,
    BadObject,
    Throw,
    BadCode,
    ArrayOpsUnsupported,
    /// 数组下标越界：(idx, len)
    ArrayIndexOob(usize, usize),
    /// 显式 throw，携带异常对象句柄
    JavaThrow(u32),
}

pub type R<T> = core::result::Result<T, InterpErr>;

const MAX_FRAMES: usize = 1024;

#[derive(Debug, Clone)]
pub struct Obj {
    pub class: String,
    /// 字段槽：key = field_idx
    pub fields: BTreeMap<u32, u32>,
    /// 数组载荷（非数组为 None）。每个元素占 1 个 u32 槽；
    /// 宽元素（J/D）按 DEX 口径占 2 个槽，槽数 = len * elem_slots。
    pub arr: Option<Vec<u32>>,
    /// 数组元素占用槽数：1 或 2
    pub elem_slots: u8,
    /// 字符串内容（String / StringBuilder）；其它对象为 None
    pub text: Option<String>,
    /// 子视图句柄（LinearLayout 等容器用；其它对象为空）
    pub children: Vec<u32>,
    /// 控件背景描述串（宿主给的，渲染用）
    pub bg: Option<String>,
    /// 文字颜色描述串（宿主给的，渲染用）
    pub fg: Option<String>,
    /// 字号（sp）；None 用默认
    pub sp: Option<f32>,
    /// 对齐方式（center / center_horizontal / right）
    pub gravity: Option<String>,
    /// 固定高度（dp），None 按内容
    pub height: Option<f32>,
    /// 内边距 [左 上 右 下]（dp）
    pub pad: [Option<f32>; 4],
}

#[derive(Debug, Clone)]
struct Frame {
    /// 方法 id 属于哪个 dex（0 = 主 dex）
    dex: u32,
    mid: u32,
    pc: usize,
    regs: Vec<u32>,
    pending_ret: Option<u64>,
}

enum Step {
    Next(usize),
    Ret(u64),
}

/// 宿主侧视图规格：类名（simple）、资源 id、XML 上的 android:onClick 方法名。
#[derive(Debug, Clone, Default)]
pub struct ViewSpec {
    pub class: String,
    pub id: u32,
    pub onclick: Option<String>,
    /// 背景：宿主解析后的描述串（"#aarrggbb" 或 "png:<hex>"），空表示无
    pub bg: Option<String>,
    /// 文字颜色：宿主解析后的 "#aarrggbb"，空表示默认
    pub fg: Option<String>,
    /// 字号（sp）；None 用默认
    pub sp: Option<f32>,
    /// 对齐方式（center / center_horizontal / right）
    pub gravity: Option<String>,
    /// 固定高度（dp），None 按内容
    pub height: Option<f32>,
    /// 内边距 [左 上 右 下]（dp）
    pub pad: [Option<f32>; 4],
}

impl ViewSpec {
    pub fn new(class: &str) -> Self {
        ViewSpec {
            class: String::from(class),
            id: 0,
            onclick: None,
            bg: None,
            fg: None,
            sp: None,
            gravity: None,
            height: None,
            pad: [None, None, None, None],
        }
    }
    pub fn with_id(mut self, id: u32) -> Self {
        self.id = id;
        self
    }
    pub fn with_onclick(mut self, name: &str) -> Self {
        self.onclick = Some(String::from(name));
        self
    }
}

/// 宿主侧布局树节点：resources.arsc + AXML 解析后交给解释器实例化的视图。
#[derive(Debug, Clone)]
pub enum UiNode {
    /// Android 容器控件（例如 LinearLayout），带子节点
    Container(ViewSpec, Vec<UiNode>),
    /// Android 文本控件（spec + 初始文本）
    Text(ViewSpec, Option<String>),
}

/// 视图的运行时元数据：资源 id 与 XML 上绑定的点击方法名
#[derive(Debug, Clone, Default)]
pub struct ViewMeta {
    pub id: u32,
    pub onclick: Option<String>,
    /// setOnClickListener 注册的监听器句柄（0 = 未注册）
    pub listener: u32,
}

pub struct Interp<'a> {
    dex: &'a DexFile<'a>,
    /// 全部 dex，0 号就是主 dex（dex 字段）
    dexs: Vec<&'a DexFile<'a>>,
    frames: Vec<Frame>,
    objects: Vec<Obj>,
    static_fields: BTreeMap<u32, u32>,
    pub max_frames: usize,
    /// 最近一次执行到的 pc（字节偏移），出错时便于定位
    pub last_pc: usize,
    /// 最近一次执行的 opcode
    pub last_op: u8,
    /// 被处理器接住的异常对象（供 move-exception 取用）
    pending_ex: Option<u32>,
    /// native/桩调用日志（诊断用，例如 "StringBuilder.toString() = KiraX 42"）
    pub native_log: Vec<String>,
    /// setContentView(int) 的资源解析器：resid → 布局树（由宿主提供）
    layouts: Option<alloc::boxed::Box<dyn Fn(u32) -> Option<UiNode>>>,
    /// setText(int) 的字符串资源解析器：resid → 文案（由宿主提供）
    res_text: Option<alloc::boxed::Box<dyn Fn(u32) -> Option<String>>>,
    /// 视图句柄 → (资源 id, 点击方法名)
    views: BTreeMap<u32, ViewMeta>,
    /// 最近一次 setContentView 的根视图（监听器里没有 Activity 引用时兜底）
    root: u32,
}

impl<'a> Interp<'a> {
    pub fn new(dex: &'a DexFile<'a>) -> Self {
        Interp {
            dex,
            dexs: vec![dex],
            frames: Vec::new(),
            objects: Vec::new(),
            static_fields: BTreeMap::new(),
            max_frames: MAX_FRAMES,
            last_pc: 0,
            last_op: 0,
            pending_ex: None,
            native_log: Vec::new(),
            layouts: None,
            res_text: None,
            views: BTreeMap::new(),
            root: 0,
        }
    }

    /// 追加多 dex 包里的其余 dex（classes2.dex 起）
    pub fn with_dexs(mut self, extra: Vec<&'a DexFile<'a>>) -> Self {
        for e in extra {
            self.dexs.push(e);
        }
        self
    }

    fn dex_at(&self, i: usize) -> &'a DexFile<'a> {
        self.dexs.get(i).copied().unwrap_or(self.dex)
    }

    /// 跨全部 dex 找方法：class/name/原型 三者匹配，返回 (dex 序号, method id)
    fn find_any(&self, class: &str, name: &str, shorty: &str) -> Option<(usize, u32)> {
        for (i, d) in self.dexs.iter().enumerate() {
            if let Some(m) = d
                .methods
                .iter()
                .find(|m| m.class == class && m.name == name && m.shorty == shorty)
            {
                return Some((i, m.idx));
            }
        }
        None
    }

    /// 挂上资源布局解析器，使 setContentView(R.layout.x) 能真正 inflate 出视图树
    /// 挂上 setText(int) 的字符串资源解析器
    pub fn with_res_text(mut self, f: alloc::boxed::Box<dyn Fn(u32) -> Option<String>>) -> Self {
        self.res_text = Some(f);
        self
    }

    pub fn with_layouts(mut self, f: alloc::boxed::Box<dyn Fn(u32) -> Option<UiNode>>) -> Self {
        self.layouts = Some(f);
        self
    }

    fn build_ui(&mut self, node: &UiNode) -> u32 {
        match node {
            UiNode::Container(spec, kids) => {
                let cls = alloc::format!("Landroid/widget/{};", spec.class);
                let h = self.alloc_obj(cls);
                self.views.insert(h, ViewMeta { id: spec.id, onclick: spec.onclick.clone(), listener: 0 });
                if let Some(o) = self.objects.get_mut(h as usize - 1) {
                    o.bg = spec.bg.clone();
                    o.fg = spec.fg.clone();
                    o.sp = spec.sp;
                    o.gravity = spec.gravity.clone();
                    o.height = spec.height;
                    o.pad = spec.pad;
                }
                let mut handles = Vec::with_capacity(kids.len());
                for k in kids {
                    handles.push(self.build_ui(k));
                }
                if let Some(o) = self.objects.get_mut(h as usize - 1) {
                    o.children.extend(handles.iter().copied());
                }
                h
            }
            UiNode::Text(spec, text) => {
                let cls = alloc::format!("Landroid/widget/{};", spec.class);
                let h = self.alloc_obj(cls);
                self.views.insert(h, ViewMeta { id: spec.id, onclick: spec.onclick.clone(), listener: 0 });
                if let Some(o) = self.objects.get_mut(h as usize - 1) {
                    o.bg = spec.bg.clone();
                    o.fg = spec.fg.clone();
                    o.sp = spec.sp;
                    o.gravity = spec.gravity.clone();
                    o.height = spec.height;
                    o.pad = spec.pad;
                }
                if let Some(t) = text {
                    if let Some(o) = self.objects.get_mut(h as usize - 1) {
                        o.text = Some(t.clone());
                    }
                }
                h
            }
        }
    }

    /// 同步执行一个 Runnable：找到它的 run()V 就跑，找不到就记日志
    fn run_runnable(&mut self, task: u32) {
        if task == 0 {
            return;
        }
        let cls = match self.objects.get(task as usize - 1) {
            Some(o) => o.class.clone(),
            None => return,
        };
        let mid = self
            .dex
            .methods
            .iter()
            .find(|m| m.class == cls && m.name == "run" && m.shorty == "()V")
            .map(|m| m.idx);
        if let Some(mid) = mid {
            if let Err(e) = self.invoke_instance(mid, task, &[], false) {
                self.native_log.push(alloc::format!("run() 执行失败: {:?}", e));
            }
        } else {
            self.native_log.push(alloc::format!("run(): {} 没有 run()V，跳过", type_short(&cls)));
        }
    }

    /// 按资源 id 在视图树里找控件（等价 Activity.findViewById）
    pub fn find_view(&self, root: u32, id: u32) -> Option<u32> {
        if root == 0 {
            return None;
        }
        if self.views.get(&root).map(|m| m.id == id).unwrap_or(false) {
            return Some(root);
        }
        let o = self.objects.get(root as usize - 1)?;
        for c in &o.children {
            if let Some(h) = self.find_view(*c, id) {
                return Some(h);
            }
        }
        None
    }

    /// Activity 里带 content view 的那个对象句柄
    pub fn activity_handle(&self, class: &str) -> Option<u32> {
        self.objects
            .iter()
            .enumerate()
            .find(|(_, o)| o.class == class && o.fields.contains_key(&u32::MAX))
            .map(|(i, _)| i as u32 + 1)
    }

    /// 模拟一次点击：找到控件，若 XML 上写了 android:onClick 就真的调用该方法
    pub fn click(&mut self, activity: u32, view_id: u32) -> R<Option<u32>> {
        let root = self.content_view(activity).ok_or(InterpErr::BadObject)?;
        let v = self.find_view(root, view_id).ok_or(InterpErr::BadObject)?;
        // 1) 优先走 setOnClickListener 注册的监听器（真实 APK 的常规写法）
        let listener = self.views.get(&v).map(|m| m.listener).unwrap_or(0);
        if listener != 0 {
            let lcls = self.objects.get(listener as usize - 1).ok_or(InterpErr::BadObject)?.class.clone();
            if let Some((ldex, mid)) = self.find_any(&lcls, "onClick", "(Landroid/view/View;)V") {
                self.native_log.push(alloc::format!(
                    "click(#{:#010x}) -> {}.onClick(View) listener#{}",
                    view_id,
                    type_short(&lcls),
                    listener
                ));
                self.invoke_full(ldex, mid, Some(listener), &[v], false)?;
                return Ok(Some(v));
            }
            self.native_log.push(alloc::format!(
                "click(#{:#010x}): 监听器 {} 没有 onClick(View)V，回退到 android:onClick",
                view_id,
                type_short(&lcls)
            ));
        }
        // 2) 回退到布局 XML 上的 android:onClick
        let onclick = match self.views.get(&v).and_then(|m| m.onclick.clone()) {
            Some(n) => n,
            None => {
                self.native_log.push(alloc::format!("click(#{:#010x}): 既无监听器也无 android:onClick", view_id));
                return Ok(None);
            }
        };
        let cls = self.objects.get(activity as usize - 1).ok_or(InterpErr::BadObject)?.class.clone();
        let (odex, mid) = self
            .find_any(&cls, onclick.as_str(), "(Landroid/view/View;)V")
            .ok_or(InterpErr::NoSuchMethod)?;
        self.native_log.push(alloc::format!("click(#{:#010x}) -> {}(View) view#{}", view_id, onclick, v));
        self.invoke_full(odex, mid, Some(activity), &[v], false)?;
        Ok(Some(v))
    }

    /// 入口：按 类描述符或短名/方法名/原型 调用静态方法。proto 如 "(I)I"。
    pub fn invoke_static(&mut self, class: &str, name: &str, proto: &str, args: &[u32]) -> R<u64> {
        for (i, d) in self.dexs.iter().enumerate() {
            for m in &d.methods {
                let class_ok = m.class == class
                    || (!class.starts_with('L')
                        && m.class.starts_with('L')
                        && type_short(&m.class) == class);
                if class_ok && m.name == name && m.shorty == proto {
                    let mid = m.idx;
                    return self.invoke_full(i, mid, None, args, true);
                }
            }
        }
        Err(InterpErr::NoSuchMethod)
    }

    pub fn invoke_method(&mut self, mid: u32, args: &[u32], entry: bool) -> R<u64> {
        self.invoke_full(0, mid, None, args, entry)
    }

    /// 指定 dex 的静态方法调用（跨 dex 入口）
    pub fn invoke_in_dex(&mut self, dex_idx: usize, mid: u32, args: &[u32], entry: bool) -> R<u64> {
        self.invoke_full(dex_idx, mid, None, args, entry)
    }

    /// 实例方法调用：receiver 作为 this 占第一个入参寄存器
    pub fn invoke_instance(&mut self, mid: u32, recv: u32, args: &[u32], entry: bool) -> R<u64> {
        self.invoke_full(0, mid, Some(recv), args, entry)
    }

    fn invoke_full(
        &mut self,
        dex_idx: usize,
        mid: u32,
        recv: Option<u32>,
        args: &[u32],
        entry: bool,
    ) -> R<u64> {
        if entry {
            self.frames.clear();
        }
        let d0 = self.dex_at(dex_idx);
        let m = d0.method(mid).ok_or(InterpErr::NoSuchMethod)?.clone();
        if self.frames.len() >= self.max_frames {
            return Err(InterpErr::StackOverflow);
        }
        let widths = param_widths(&m.params);
        let need: usize = widths.iter().map(|w| *w as usize).sum();
        if args.len() < need {
            return Err(InterpErr::BadInvoke);
        }
        if m.code_off < 0 {
            return self.native_call(&m, recv, args, &widths);
        }
        // 帧里入参寄存器 = this（若有）+ 参数，宽度表同步
        let mut all_args: Vec<u32> = Vec::with_capacity(args.len() + 1);
        let mut all_widths: Vec<u32> = Vec::with_capacity(widths.len() + 1);
        if let Some(r) = recv {
            all_args.push(r);
            all_widths.push(1);
        }
        all_args.extend_from_slice(args);
        all_widths.extend_from_slice(&widths);
        let (args, widths) = (all_args.as_slice(), all_widths.as_slice());
        let (insns, registers, ins_size, _outs) =
            code_insns(d0.data, m.code_off as u32).ok_or(InterpErr::BadCode)?;
        let _ = insns;
        let mut regs = vec![0u32; registers as usize];
        // DEX 口径：入参占用**最后** ins 个寄存器（v(registers-ins) 起），不是从 v0 开始
        let (mut src, mut dst) = (0usize, (registers as usize).saturating_sub(ins_size as usize));
        for w in widths {
            if *w == 2 {
                if src + 1 < args.len() && dst + 1 < regs.len() {
                    regs[dst] = args[src];
                    regs[dst + 1] = args[src + 1];
                }
                src += 2;
                dst += 2;
            } else {
                if src < args.len() && dst < regs.len() {
                    regs[dst] = args[src];
                }
                src += 1;
                dst += 1;
            }
        }
        self.frames.push(Frame { dex: dex_idx as u32, mid, pc: 0, regs, pending_ret: None });
        self.run()
    }

    /// 接收者真实类型上的方法解析（类 → 父类 → 接口），找不到就沿用静态解析结果
    fn resolve_virtual(&self, dex_idx: usize, mid: u32, recv: u32) -> (usize, u32) {
        if recv == 0 {
            return (dex_idx, mid);
        }
        let actual = match self.objects.get(recv as usize - 1) {
            Some(o) => o.class.clone(),
            None => return (dex_idx, mid),
        };
        let declared = match self.dex_at(dex_idx).method(mid) {
            Some(m) => m,
            None => return (dex_idx, mid),
        };
        // 构造器永不派发：子类的 <init> 里 invoke-direct 调父类 <init> 是常态
        if declared.name == "<init>" || declared.name == "<clinit>" {
            return (dex_idx, mid);
        }
        if declared.class == actual {
            return (dex_idx, mid);
        }
        let (name, shorty) = (declared.name.clone(), declared.shorty.clone());
        // 实现类可能在任意一个 dex 里：逐 dex 走类型链
        for (i, d) in self.dexs.iter().enumerate() {
            if !d.hierarchy.is_empty() && !d.hierarchy.iter().any(|(n, _, _)| *n == actual) {
                if !d.methods.iter().any(|m| m.class == actual) {
                    continue; // 这个 dex 里根本没这个类
                }
            }
            for c in d.chain(&actual) {
                if let Some(m) = d
                    .methods
                    .iter()
                    .find(|m| m.class == c && m.name == name && m.shorty == shorty && m.code_off >= 0)
                {
                    return (i, m.idx);
                }
            }
        }
        (dex_idx, mid)
    }

    /// 解释循环：执行栈顶帧直到它 return（嵌套调用在 step 内递归完成）
    fn run(&mut self) -> R<u64> {
        loop {
            let Some(top) = self.frames.last() else { break };
            let fdex = top.dex as usize;
            let d = self.dex_at(fdex);
            let m = d.method(top.mid).ok_or(InterpErr::NoSuchMethod)?.clone();
            let (insns, _r, _i, _o) =
                code_insns(d.data, m.code_off as u32).ok_or(InterpErr::BadCode)?;
            let mid = top.mid;
            let pc = top.pc;
            self.last_pc = pc;
            self.last_op = (word(insns, pc)? & 0xff) as u8;
            match self.step(d, fdex, &m, insns, pc) {
                Ok(Step::Next(n)) => {
                    self.frames.last_mut().unwrap().pc = n;
                }
                Ok(Step::Ret(v)) => {
                    self.frames.pop();
                    return Ok(v);
                }
                Err(e) => {
                    // 先在当前帧的 try/catch 表里找接得住的处理器
                    if let Some((hpc, obj)) = self.find_handler(fdex, mid, self.last_pc, &e)? {
                        self.pending_ex = Some(obj);
                        self.frames.last_mut().unwrap().pc = hpc;
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        Err(InterpErr::BadCode)
    }

    // ------------------------------------------------------------------
    // 指令执行（格式长度以 DEX 规范 code units 计）
    // ------------------------------------------------------------------

    fn step(
        &mut self,
        d: &'a DexFile<'a>,
        dex_idx: usize,
        _m: &Method,
        insns: &[u8],
        pc: usize,
    ) -> R<Step> {
        let w = word(insns, pc)?;
        let op = (w & 0xff) as u8;
        let inst = (w >> 8) as u16;

        macro_rules! nxt {
            ($units:expr) => {
                Step::Next(pc + ($units as usize) * 2)
            };
        }

        Ok(match op {
            // ---------- 10x / 12x / 22x / 32x ----------
            0x00 => nxt!(1), // nop
            0x01..=0x09 => {
                // move 系
                let f16 = matches!(op, 0x02 | 0x05 | 0x08);
                let f32 = matches!(op, 0x03 | 0x06 | 0x09);
                let wide = matches!(op, 0x04 | 0x05 | 0x06);
                let (a, b) = if f32 {
                    (word(insns, pc + 2)? as usize, word(insns, pc + 4)? as usize)
                } else if f16 {
                    ((inst & 0xff) as usize, (inst >> 8) as usize)
                } else {
                    ((inst & 0x0f) as usize, (inst >> 4) as usize)
                };
                let v = self.reg(a)?;
                if wide {
                    let v2 = self.reg(a + 1)?;
                    self.set_reg(b, v)?;
                    self.set_reg(b + 1, v2)?;
                } else {
                    self.set_reg(b, v)?;
                }
                nxt!(if f32 { 3 } else if f16 { 2 } else { 1 })
            }
            0x0a..=0x0c => {
                // move-result / -wide / -object（11x：AA 是整字节寄存器号）
                let a = (inst & 0xff) as usize;
                let wide = op == 0x0b;
                let v = self.top().pending_ret.ok_or(InterpErr::BadCode)?;
                self.set_reg(a, (v & 0xffff_ffff) as u32)?;
                if wide {
                    self.set_reg(a + 1, (v >> 32) as u32)?;
                }
                nxt!(1)
            }
            0x0e => Step::Ret(0), // return-void
            0x0f => Step::Ret(self.reg((inst & 0xff) as usize)? as u64),
            0x10 => {
                let a = (inst & 0xff) as usize;
                let lo = self.reg(a)?;
                let hi = self.reg(a + 1)?;
                Step::Ret(((hi as u64) << 32) | lo as u64)
            }
            0x11 => Step::Ret(self.reg((inst & 0xff) as usize)? as u64),

            // ---------- 常量 ----------
            0x12 => {
                // 11n：A 在高半字节，lit4 在低半字节（有符号）
                let a = (inst >> 4) as usize;
                let lit = (inst & 0x0f) as i32;
                let b = (lit << 28) >> 28;
                self.set_reg(a, b as u32)?;
                nxt!(1)
            }
            0x13 => {
                let a = (inst & 0xff) as usize;
                let b = word(insns, pc + 2)? as i16 as i32;
                self.set_reg(a, b as u32)?;
                nxt!(2)
            }
            0x14 => {
                let a = (inst & 0xff) as usize;
                let b = i32_at(insns, pc + 2)?;
                self.set_reg(a, b as u32)?;
                nxt!(3)
            }
            0x15 => {
                let a = (inst & 0xff) as usize;
                let b = (word(insns, pc + 2)? as i16 as i32) << 16;
                self.set_reg(a, b as u32)?;
                nxt!(2)
            }
            0x16 => {
                let a = (inst & 0xff) as usize;
                let b = word(insns, pc + 2)? as i16 as i64;
                self.set_wide(a, b)?;
                nxt!(2)
            }
            0x17 => {
                let a = (inst & 0xff) as usize;
                let b = i32_at(insns, pc + 2)? as i64;
                self.set_wide(a, b)?;
                nxt!(3)
            }
            0x18 => {
                let a = (inst & 0xff) as usize;
                let b = u64_at(insns, pc + 2)?;
                self.set_wide(a, b as i64)?;
                nxt!(5)
            }
            0x19 => {
                let a = (inst & 0xff) as usize;
                let b = ((word(insns, pc + 2)? as u64) << 32) as i64;
                self.set_wide(a, b)?;
                nxt!(2)
            }
            0x1a | 0x1b => {
                let a = (inst & 0xff) as usize;
                let sidx = if op == 0x1a {
                    word(insns, pc + 2)? as usize
                } else {
                    u32_at(insns, pc + 2)? as usize
                };
                let s = d.strings.get(sidx).cloned().unwrap_or_default();
                let h = self.alloc_string(s);
                self.set_reg(a, h)?;
                nxt!(if op == 0x1a { 2 } else { 3 })
            }
            0x1c => {
                // const-class（21c，2 units）：vAA = type@BBBB 的类对象
                let a = (inst & 0xff) as usize;
                let t = word(insns, pc + 2)? as usize;
                let desc = d.types.get(t).cloned().unwrap_or_default();
                let h = self.alloc_obj(String::from("Ljava/lang/Class;"));
                self.set_text(h, desc)?;
                self.set_reg(a, h)?;
                nxt!(2)
            }
            0x0d => {
                // move-exception vAA
                let a = (inst & 0xff) as usize;
                let h = self.pending_ex.take().ok_or(InterpErr::BadCode)?;
                self.set_reg(a, h)?;
                nxt!(1)
            }
            0x1d | 0x1e => nxt!(1), // monitor-enter / monitor-exit（无并发语义，no-op）
            0x1f => nxt!(2), // check-cast（省略类型校验，语义兼容）
            0x20 => {
                // instance-of（22c，2 units）：vA = (vB instanceof type@CCCC)
                let a = (inst >> 4) as usize;
                let b = (inst & 0x0f) as usize;
                let t = word(insns, pc + 2)? as usize;
                let target = d.types.get(t).cloned().unwrap_or_default();
                let h = self.reg(b)?;
                let yes = self.instance_of(h, &target);
                self.set_reg(a, if yes { 1 } else { 0 })?;
                nxt!(2)
            }
            0x21 => {
                // array-length（12x）：A=高（目标）、B=低（数组）
                let a = (inst >> 4) as usize;
                let b = (inst & 0x0f) as usize;
                let h = self.reg(b)?;
                let len = self.array_len(h)?;
                self.set_reg(a, len as u32)?;
                nxt!(1)
            }
            0x22 => {
                // new-instance（21c，2 units）
                let a = (inst & 0xff) as usize;
                let t = word(insns, pc + 2)? as usize;
                let cls = d.types.get(t).cloned().unwrap_or_default();
                let h = self.alloc_obj(cls);
                self.set_reg(a, h)?;
                nxt!(2)
            }
            0x23 => {
                // new-array（22c，2 units）：A=高半字节（目标）、B=低半字节（长度）、type=word1
                let a = (inst >> 4) as usize;
                let b = (inst & 0x0f) as usize;
                let t = word(insns, pc + 2)? as usize;
                let ty = d.types.get(t).cloned().unwrap_or_default();
                let len = self.reg(b)?;
                let h = self.alloc_array(ty, len as usize)?;
                self.set_reg(a, h)?;
                nxt!(2)
            }
            0x24 | 0x25 => {
                // filled-new-array（35c，3 units）：结果走 pending_ret，由 move-result-object 取
                let n = if op == 0x24 { (inst >> 4) as usize } else { inst as usize };
                let t = word(insns, pc + 2)? as usize;
                let desc = d.types.get(t).cloned().unwrap_or_default();
                let slots = if op == 0x24 {
                    (word(insns, pc + 4)? as u32) | (((inst as u32) & 0x0f) << 16)
                } else {
                    0
                };
                let first_reg = if op == 0x24 {
                    0usize
                } else {
                    word(insns, pc + 4)? as usize
                };
                let h = self.alloc_array(desc.clone(), n)?;
                for i in 0..n {
                    let r = if op == 0x24 {
                        ((slots >> (i * 4)) & 0x0f) as usize
                    } else {
                        first_reg + i
                    };
                    let v = self.reg(r)?;
                    self.array_put(h, i, 0x4b, false, v as u64)?;
                }
                self.top_mut().pending_ret = Some(h as u64);
                nxt!(3)
            }
            0x26 => {
                // fill-array-data（31t，3 units）：用 payload 覆盖数组内容
                let a = (inst & 0xff) as usize;
                let off = i32_at(insns, pc + 2)? as i32;
                let mut payload = (pc as i32 + off * 2) as usize;
                // 容错：个别打包器不按 code unit 给 offset，向前找 4 字节对齐的 payload 标识
                if word(insns, payload).unwrap_or(0) != 0x0300 {
                    let mut q = ((pc + 3) / 4) * 4 + 4;
                    while q + 8 <= insns.len() {
                        if word(insns, q).unwrap_or(0) == 0x0300 {
                            payload = q;
                            break;
                        }
                        q += 4;
                    }
                }
                let h = self.reg(a)?;
                self.fill_array_data(h, insns, payload)?;
                nxt!(3)
            }
            0x27 => {
                // throw vAA
                let a = (inst & 0xff) as usize;
                let h = self.reg(a)?;
                return Err(InterpErr::JavaThrow(h));
            }

            // ---------- goto ----------
            0x28 => {
                let off = ((inst as i8) as i32) * 2;
                Step::Next((pc as i32 + off) as usize)
            }
            0x29 => {
                let off = (word(insns, pc + 2)? as i16 as i32) * 2;
                Step::Next((pc as i32 + off) as usize)
            }
            0x2a => {
                let off = i32_at(insns, pc + 2)? * 2;
                Step::Next((pc as i32 + off) as usize)
            }
            0x2b => {
                // packed-switch（31t，3 units）：vAA，payload 在 pc + off
                let a = (inst & 0xff) as usize;
                let off = i32_at(insns, pc + 2)? as i32;
                let v = self.reg(a)? as i32;
                Step::Next(self.packed_switch(insns, pc, (pc as i32 + off * 2) as usize, v))
            }
            0x2c => {
                // sparse-switch（31t，3 units）：vAA，payload 在 pc + off
                let a = (inst & 0xff) as usize;
                let off = i32_at(insns, pc + 2)? as i32;
                let v = self.reg(a)? as i32;
                Step::Next(self.sparse_switch(insns, pc, (pc as i32 + off * 2) as usize, v))
            }

            // ---------- cmp（23x，2 units） ----------
            0x2f | 0x30 => return Err(InterpErr::UnsupportedOp(op)), // double 比较（路线图）
            0x31 => {
                // cmp-long（23x，2 units：A=word0 低 8，B=word1 低字节、C=word1 高字节）
                let a = (inst & 0xff) as usize;
                let w1 = word(insns, pc + 2)?;
                let b = (w1 & 0xff) as usize;
                let c = (w1 >> 8) as usize;
                let bv = self.wide(b)?;
                let cv = self.wide(c)?;
                self.set_reg(a, (bv.cmp(&cv) as i32) as u32)?;
                nxt!(2)
            }

            // ---------- if-test（22t，2 units：A/B 在 inst 高低半字节，off=word1） ----------
            0x32..=0x37 => {
                // 22t：A 高半字节、B 低半字节（顺序决定 lt/gt 的方向）
                let a = (inst >> 4) as usize;
                let b = (inst & 0x0f) as usize;
                let off = (word(insns, pc + 2)? as i16 as i32) * 2;
                let va = self.reg(a)? as i32;
                let vb = self.reg(b)? as i32;
                let taken = match op {
                    0x32 => va == vb, // if-eq
                    0x33 => va != vb, // if-ne
                    0x34 => va < vb,  // if-lt
                    0x35 => va >= vb, // if-ge
                    0x36 => va > vb,  // if-gt
                    _ => va <= vb,     // if-le
                };
                Step::Next(if taken { (pc as i32 + off) as usize } else { pc + 4 })
            }
            // if-testz（21t，2 units）
            0x38..=0x3d => {
                let a = (inst & 0xff) as usize;
                let off = (word(insns, pc + 2)? as i16 as i32) * 2;
                let va = self.reg(a)? as i32;
                let taken = match op {
                    0x38 => va == 0, // if-eqz
                    0x39 => va != 0, // if-nez
                    0x3a => va < 0,  // if-ltz
                    0x3b => va >= 0, // if-gez
                    0x3c => va > 0,  // if-gtz
                    _ => va <= 0,    // if-lez
                };
                Step::Next(if taken { (pc as i32 + off) as usize } else { pc + 4 })
            }

            // ---------- 数组（未实现） ----------
            0x3e | 0x3f => return Err(InterpErr::UnsupportedOp(op)),

            // ---------- 数组读写（23x，2 units） ----------
            // 0x44..=0x4a aget 系：A=目标、B=数组、C=下标
            // 0x4b..=0x51 aput 系：A=值、B=数组、C=下标
            0x44..=0x51 => {
                let a = (inst & 0xff) as usize;
                let b = (word(insns, pc + 2)? & 0xff) as usize;
                let c = (word(insns, pc + 2)? >> 8) as usize;
                let h = self.reg(b)?;
                let idx = self.reg(c)? as usize;
                let wide = matches!(op, 0x45 | 0x4c);
                if op <= 0x4a {
                    let v = self.array_get(h, idx, wide, op)?;
                    match (wide, op) {
                        (true, _) => self.set_wide(a, v as i64)?,
                        _ => self.set_reg(a, v as u32)?,
                    }
                } else {
                    let v = if wide { self.wide(a)? } else { self.reg(a)? as u64 };
                    self.array_put(h, idx, op - 0x07, wide, v)?;
                }
                nxt!(2)
            }

            // ---------- 实例字段 iget/iput（22c，2 units：A=word0 低 4、B=word0 高 4，idx=word1） ----------
            0x52..=0x5f => {
                // 22c：A 高半字节（值寄存器）、B 低半字节（对象寄存器）
                let a = (inst >> 4) as usize;
                let b = (inst & 0x0f) as usize;
                let fidx = word(insns, pc + 2)? as u32;
                if op <= 0x58 {
                    let obj = self.reg(b)?;
                    let v = self.instance_field(obj, fidx)?;
                    self.set_reg(a, v)?;
                } else {
                    let v = self.reg(a)?;
                    let obj = self.reg(b)?;
                    self.set_instance_field(obj, fidx, v)?;
                }
                nxt!(2)
            }
            // 静态字段 sget/sput（21c，2 units）
            0x60..=0x6d => {
                let a = (inst & 0xff) as usize;
                let fidx = word(insns, pc + 2)? as u32;
                if op < 0x67 {
                    let v = self.static_fields.get(&fidx).copied().unwrap_or(0);
                    self.set_reg(a, v)?;
                } else {
                    let v = self.reg(a)?;
                    self.static_fields.insert(fidx, v);
                }
                nxt!(2)
            }

            // ---------- 一元/转换（12x，1 unit） ----------
            0x7b..=0x8f => {
                // 12x：A 高半字节、B 低半字节
                let a = (inst >> 4) as usize;
                let b = (inst & 0x0f) as usize;
                match op {
                    0x7b => {
                        let v = (self.reg(b)? as i32).wrapping_neg() as u32;
                        self.set_reg(a, v)?;
                    }
                    0x7c => {
                        let v = !self.reg(b)?;
                        self.set_reg(a, v)?;
                    }
                    0x7d => {
                        let v = self.wide(b)?.wrapping_neg();
                        self.set_wide(a, v as i64)?;
                    }
                    0x7e => {
                        let v = !self.wide(b)?;
                        self.set_wide(a, v as i64)?;
                    }
                    0x81 => {
                        let v = self.reg(b)? as i32 as i64;
                        self.set_wide(a, v)?;
                    }
                    0x84 => {
                        let v = (self.wide(b)? & 0xffff_ffff) as u32;
                        self.set_reg(a, v)?;
                    }
                    0x7f => {
                        let v = -f32::from_bits(self.reg(b)?);
                        self.set_reg(a, v.to_bits())?;
                    }
                    0x82 => {
                        let v = f32::from_bits(self.reg(b)?) as i32 as u32;
                        self.set_reg(a, v)?;
                    }
                    0x83 => {
                        let v = (self.reg(b)? as i32 as f32).to_bits();
                        self.set_reg(a, v)?;
                    }
                    0x8d => {
                        let v = (self.reg(b)? as u8 as i8) as u32;
                        self.set_reg(a, v)?;
                    }
                    0x8e => {
                        let v = (self.reg(b)? as u8) as u32;
                        self.set_reg(a, v)?;
                    }
                    0x8f => {
                        let v = (self.reg(b)? as u16 as i16) as u32;
                        self.set_reg(a, v)?;
                    }
                    _ => return Err(InterpErr::UnsupportedOp(op)),
                }
                nxt!(1)
            }

            // ---------- 二进制 int（23x，2 units：A=word0 低 8，B=word1 低字节、C=word1 高字节） ----------
            0x90..=0x9a => {
                let a = (inst & 0xff) as usize;
                let w1 = word(insns, pc + 2)?;
                let b = (w1 & 0xff) as usize;
                let c = (w1 >> 8) as usize;
                let x = self.reg(b)? as i32;
                let y = self.reg(c)? as i32;
                let v = binop_int(op, x, y)?;
                self.set_reg(a, v as u32)?;
                nxt!(2)
            }
            // 二进制 long（23x，2 units）
            0x9b..=0xa5 => {
                let a = (inst & 0xff) as usize;
                let w1 = word(insns, pc + 2)?;
                let b = (w1 & 0xff) as usize;
                let c = (w1 >> 8) as usize;
                let x = self.wide(b)? as i64;
                let y = self.wide(c)? as i64;
                let v = binop_long(op, x, y)?;
                self.set_wide(a, v)?;
                nxt!(2)
            }
            // 二进制 float（23x，2 units）：寄存器里存 f32 的位模式
            0xa6..=0xaa => {
                let a = (inst & 0xff) as usize;
                let w1 = word(insns, pc + 2)?;
                let b = (w1 & 0xff) as usize;
                let c = (w1 >> 8) as usize;
                let x = f32::from_bits(self.reg(b)?);
                let y = f32::from_bits(self.reg(c)?);
                let v = binop_float(op, x, y);
                self.set_reg(a, v.to_bits())?;
                nxt!(2)
            }
            0xab..=0xaf => return Err(InterpErr::UnsupportedOp(op)), // double binop（路线图）

            // cmpl-float / cmpg-float（23x）：A=结果（-1/0/1），B、C 为操作数
            0x2d | 0x2e => {
                let a = (inst & 0xff) as usize;
                let w1 = word(insns, pc + 2)?;
                let b = (w1 & 0xff) as usize;
                let c = (w1 >> 8) as usize;
                let x = f32::from_bits(self.reg(b)?);
                let y = f32::from_bits(self.reg(c)?);
                let v: i32 = if x.is_nan() || y.is_nan() {
                    if op == 0x2e { 1 } else { -1 } // cmpg 用 1，cmpl 用 -1
                } else if x > y {
                    1
                } else if x < y {
                    -1
                } else {
                    0
                };
                self.set_reg(a, v as u32)?;
                nxt!(2)
            }

            // ---------- binop/2addr（12x，1 unit） ----------
            0xb0..=0xcf => {
                // 12x：A 高半字节、B 低半字节
                let a = (inst >> 4) as usize;
                let b = (inst & 0x0f) as usize;
                if op <= 0xba {
                    let x = self.reg(a)? as i32;
                    let y = self.reg(b)? as i32;
                    let v = binop_int_2addr(op, x, y)?;
                    self.set_reg(a, v as u32)?;
                } else if op <= 0xc5 {
                    let x = self.wide(a)? as i64;
                    let y = self.wide(b)? as i64;
                    let v = binop_long_2addr(op, x, y)?;
                    self.set_wide(a, v)?;
                } else if op <= 0xca {
                    let x = f32::from_bits(self.reg(a)?);
                    let y = f32::from_bits(self.reg(b)?);
                    let v = binop_float(op - 0x20, x, y); // 0xc6.. 与 0xa6.. 同语义
                    self.set_reg(a, v.to_bits())?;
                } else {
                    return Err(InterpErr::UnsupportedOp(op)); // double /2addr
                }
                nxt!(1)
            }

            // ---------- /lit16（22s，2 units：A=word0 高字节低 4 位、B=高字节高 4 位，lit=word1 16 位） ----------
            0xd0..=0xd7 => {
                // 22s：A 高半字节、B 低半字节
                let a = (inst >> 4) as usize;
                let b = (inst & 0x0f) as usize;
                let lit = word(insns, pc + 2)? as i16 as i32;
                let x = self.reg(b)? as i32;
                let v = binop_lit16(op, x, lit)?;
                self.set_reg(a, v as u32)?;
                nxt!(2)
            }

            // ---------- /lit8（22b，2 units） ----------
            0xd8..=0xe2 => {
                // 22b：AA 是目的寄存器；下一单元高字节是 BB（源寄存器），低字节是 lit8
                let a = (inst & 0xff) as usize;
                let w1 = word(insns, pc + 2)?;
                let b = (w1 >> 8) as usize;
                let lit = (w1 & 0xff) as i8 as i32;
                let x = self.reg(b)? as i32;
                let v = binop_lit8(op, x, lit)?;
                self.set_reg(a, v as u32)?;
                nxt!(2)
            }

            // ---------- invoke（35c / 3rc，3 units） ----------
            0x6e..=0x72 | 0x74..=0x78 => {
                let range = op >= 0x74;
                let midx = word(insns, pc + 2)? as u32;
                let m2 = d.method(midx).ok_or(InterpErr::NoSuchMethod)?.clone();
                let widths = param_widths(&m2.params);
                let mut arg_regs: Vec<u32> = Vec::new();
                // static 没有 receiver；virtual/direct/interface/super 的 slot 0 是 this
                let is_static = matches!(op, 0x71 | 0x77);
                let base = if is_static { 0usize } else { 1usize };
                let mut recv_reg = 0usize;
                if range {
                    let n = inst as usize;
                    let c = word(insns, pc + 4)? as usize;
                    let mut need = 0usize;
                    for w in &widths {
                        need += *w as usize;
                    }
                    if need + base > n {
                        return Err(InterpErr::BadInvoke);
                    }
                    let mut r = c;
                    if !is_static {
                        recv_reg = c;
                        r = c + 1;
                    }
                    for w in &widths {
                        arg_regs.push(self.reg(r)?);
                        if *w == 2 {
                            arg_regs.push(self.reg(r + 1)?);
                        }
                        r += *w as usize;
                    }
                } else {
                    // 35c：A（参数个数）在高半字节，G 在低半字节
                    let count = (inst >> 4) as usize;
                    let slots = (word(insns, pc + 4)? as u32) | ((inst as u32 & 0x0f) << 16);
                    let mut need = 0usize;
                    for w in &widths {
                        need += *w as usize;
                    }
                    if need + base > count {
                        return Err(InterpErr::BadInvoke);
                    }
                    if !is_static {
                        recv_reg = ((slots) & 0x0f) as usize;
                    }
                    let mut slot = base;
                    for w in &widths {
                        let r = ((slots >> (slot * 4)) & 0x0f) as usize;
                        arg_regs.push(self.reg(r)?);
                        if *w == 2 {
                            arg_regs.push(self.reg(r + 1)?);
                        }
                        slot += *w as usize;
                    }
                }
                let ret = if is_static {
                    self.invoke_full(dex_idx, midx, None, &arg_regs, false)?
                } else {
                    let recv = self.reg(recv_reg)?;
                    // 虚/接口调用按接收者真实类型派发；direct/super 走静态解析结果
                    let (td, tm) = if matches!(op, 0x6e | 0x72 | 0x74 | 0x78) {
                        self.resolve_virtual(dex_idx, midx, recv)
                    } else {
                        (dex_idx, midx)
                    };
                    self.invoke_full(td, tm, Some(recv), &arg_regs, false)?
                };
                self.top_mut().pending_ret = Some(ret);
                nxt!(3)
            }

            _ => return Err(InterpErr::UnsupportedOp(op)),
        })
    }

    // ------------------------------------------------------------------
    // 辅助
    // ------------------------------------------------------------------

    fn top(&self) -> &Frame {
        self.frames.last().expect("frame")
    }

    fn top_mut(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("frame")
    }

    fn reg(&self, r: usize) -> R<u32> {
        self.top().regs.get(r).copied().ok_or(InterpErr::RegOutOfBounds)
    }

    fn set_reg(&mut self, r: usize, v: u32) -> R<()> {
        if r >= self.top().regs.len() {
            return Err(InterpErr::RegOutOfBounds);
        }
        self.top_mut().regs[r] = v;
        Ok(())
    }

    fn wide(&self, r: usize) -> R<u64> {
        let lo = self.reg(r)?;
        let hi = self.reg(r + 1)?;
        Ok(((hi as u64) << 32) | lo as u64)
    }

    fn set_wide(&mut self, r: usize, v: i64) -> R<()> {
        self.set_reg(r, v as u32)?;
        self.set_reg(r + 1, (v >> 32) as u32)
    }


    // ---------------- 类型判断 / 批量填数组 ----------------
    /// 简化版 instanceof：null 永远 false；目标为 Object 时任意对象都是 true；
    /// 否则比对类短名（数组看元素类型短名）
    fn instance_of(&self, h: u32, target: &str) -> bool {
        if h == 0 {
            return false;
        }
        let Some(o) = self.objects.get(h as usize - 1) else { return false };
        if target == "Ljava/lang/Object;" {
            return true;
        }
        let t = type_short(target);
        let c = type_short(&o.class);
        c == t
    }

    fn fill_array_data(&mut self, h: u32, insns: &[u8], payload: usize) -> R<()> {
        let ident = word(insns, payload).unwrap_or(0);
        if ident != 0x0300 {
            return Err(InterpErr::BadCode);
        }
        let width = word(insns, payload + 2).unwrap_or(0) as usize;
        let size = (u32_at(insns, payload + 4).unwrap_or(0)) as usize;
        let base = payload + 8;
        let slots = if width == 8 { 2 } else { 1 };
        for i in 0..size {
            let p = base + i * width;
            if p + width > insns.len() {
                return Err(InterpErr::BadCode);
            }
            let v = match width {
                1 => insns[p] as i8 as i32 as u32,
                2 => u16::from_le_bytes([insns[p], insns[p + 1]]) as i16 as i32 as u32,
                4 => u32::from_le_bytes([insns[p], insns[p + 1], insns[p + 2], insns[p + 3]]),
                _ => return Err(InterpErr::BadCode),
            };
            self.array_put(h, i, 0x4b, slots == 2, v as u64)?;
        }
        Ok(())
    }

    // ---------------- 异常处理 ----------------
    /// 异常对应的类描述符（用于与 catch 类型比对）
    fn exc_class(&self, e: &InterpErr) -> &'static str {
        match e {
            InterpErr::ArrayIndexOob(_, _) => "Ljava/lang/ArrayIndexOutOfBoundsException;",
            InterpErr::JavaThrow(_) => "Ljava/lang/Throwable;",
            _ => "Ljava/lang/RuntimeException;",
        }
    }

    /// 在 frame 的方法里找覆盖 pc 的 catch 处理器；命中返回 (处理器 pc 字节, 异常对象句柄)
    fn find_handler(&mut self, dex_idx: usize, mid: u32, pc: usize, e: &InterpErr) -> R<Option<(usize, u32)>> {
        let dh = self.dex_at(dex_idx);
        let m = dh.method(mid).ok_or(InterpErr::NoSuchMethod)?.clone();
        if m.code_off < 0 {
            return Ok(None);
        }
        let tries = code_tries(dh.data, m.code_off as u32);
        if tries.is_empty() {
            return Ok(None);
        }
        // 异常对象：显式 throw 直接用句柄，其它错误现造一个
        let obj = match e {
            InterpErr::JavaThrow(h) => *h,
            other => {
                let cls = alloc::string::String::from(self.exc_class(other));
                self.alloc_obj(cls)
            }
        };
        let obj_short = {
            let o = self.objects.get(obj as usize - 1).ok_or(InterpErr::BadObject)?;
            let mut s = alloc::string::String::new();
            s.push_str(type_short(&o.class));
            s
        };
        let unit = (pc / 2) as u32;
        for t in &tries {
            if unit < t.start_pc || unit >= t.start_pc + t.count as u32 {
                continue;
            }
            for (ty, addr) in &t.handlers {
                let ok = match ty {
                    None => true,
                    Some(idx) => self
                        .dex
                        .types
                        .get(*idx as usize)
                        .map(|d| type_short(d) == obj_short)
                        .unwrap_or(false),
                };
                if ok {
                    return Ok(Some((*addr as usize * 2, obj)));
                }
            }
        }
        Ok(None)
    }

    // ---------------- 数组 ----------------
    /// 数组元素宽度（槽数）：J/D 占 2 槽，其余 1 槽
    fn elem_slots_of(desc: &str) -> u8 {
        if desc.starts_with("[J") || desc.starts_with("[D") { 2 } else { 1 }
    }

    fn alloc_array(&mut self, desc: String, len: usize) -> R<u32> {
        let slots = Self::elem_slots_of(&desc);
        let cap = len.checked_mul(slots as usize).ok_or(InterpErr::BadCode)?;
        self.objects.push(Obj {
            class: desc,
            fields: BTreeMap::new(),
            arr: Some(vec![0u32; cap]),
            elem_slots: slots,
            text: None,
            children: Vec::new(),
            bg: None,
            fg: None,
            sp: None,
            gravity: None,
            height: None,
            pad: [None, None, None, None],
        });
        Ok(self.objects.len() as u32)
    }

    fn arr_ref(&self, handle: u32) -> R<&Obj> {
        if handle == 0 {
            return Err(InterpErr::BadObject);
        }
        let o = self.objects.get(handle as usize - 1).ok_or(InterpErr::BadObject)?;
        if o.arr.is_none() {
            return Err(InterpErr::BadObject);
        }
        Ok(o)
    }

    fn array_len(&self, handle: u32) -> R<usize> {
        let o = self.arr_ref(handle)?;
        let n = o.arr.as_ref().unwrap().len();
        Ok(n / o.elem_slots.max(1) as usize)
    }

    fn array_get(&self, handle: u32, idx: usize, wide: bool, op: u8) -> R<u64> {
        let o = self.arr_ref(handle)?;
        let arr = o.arr.as_ref().unwrap();
        let slots = o.elem_slots.max(1) as usize;
        let len = arr.len() / slots;
        if idx >= len {
            return Err(InterpErr::ArrayIndexOob(idx, len));
        }
        if wide {
            let lo = arr[idx * slots] as u64;
            let hi = arr[idx * slots + 1] as u64;
            return Ok((hi << 32) | lo);
        }
        let raw = arr[idx * slots];
        Ok(match op {
            0x47 => (raw & 1) as u64,                          // aget-boolean
            0x48 => (raw as u8 as i8) as i32 as u32 as u64,    // aget-byte（符号扩展）
            0x49 => (raw & 0xffff) as u64,                     // aget-char
            0x4a => (raw as u16 as i16) as i32 as u32 as u64,  // aget-short（符号扩展）
            _ => raw as u64,                                   // aget / aget-object
        })
    }

    fn array_put(&mut self, handle: u32, idx: usize, op: u8, wide: bool, v: u64) -> R<()> {
        let o = self.objects.get_mut(handle as usize - 1).ok_or(InterpErr::BadObject)?;
        let slots = o.elem_slots.max(1) as usize;
        let arr = o.arr.as_mut().ok_or(InterpErr::BadObject)?;
        let len = arr.len() / slots;
        if idx >= len {
            return Err(InterpErr::ArrayIndexOob(idx, len));
        }
        if wide {
            arr[idx * slots] = v as u32;
            arr[idx * slots + 1] = (v >> 32) as u32;
            return Ok(());
        }
        let val = match op {
            0x4e => v as u32 & 1,          // aput-boolean
            0x4f => v as u32 & 0xff,       // aput-byte
            0x50 => v as u32 & 0xffff,     // aput-char
            0x51 => v as u32 & 0xffff,     // aput-short
            _ => v as u32,                 // aput / aput-object
        };
        arr[idx * slots] = val;
        Ok(())
    }

    // ---------------- switch ----------------
    fn packed_switch(&self, insns: &[u8], pc: usize, payload: usize, v: i32) -> usize {
        let ident = word(insns, payload).unwrap_or(0);
        if ident != 0x0100 {
            return pc + 6;
        }
        let size = word(insns, payload + 2).unwrap_or(0) as usize;
        let first = i32_at(insns, payload + 4).unwrap_or(0);
        if v < first {
            return pc + 6;
        }
        let k = (v as i64 - first as i64) as usize;
        if k >= size {
            return pc + 6;
        }
        let off = i32_at(insns, payload + 8 + k * 4).unwrap_or(0);
        (pc as i32 + off * 2) as usize
    }

    fn sparse_switch(&self, insns: &[u8], pc: usize, payload: usize, v: i32) -> usize {
        let ident = word(insns, payload).unwrap_or(0);
        if ident != 0x0200 {
            return pc + 6;
        }
        let size = word(insns, payload + 2).unwrap_or(0) as usize;
        let keys = payload + 4;
        let targets = keys + size * 4;
        for i in 0..size {
            let k = i32_at(insns, keys + i * 4).unwrap_or(0);
            if k == v {
                let off = i32_at(insns, targets + i * 4).unwrap_or(0);
                return (pc as i32 + off * 2) as usize;
            }
        }
        pc + 6
    }

    fn alloc_obj(&mut self, class: String) -> u32 {
        self.objects.push(Obj { class, fields: BTreeMap::new(), arr: None, elem_slots: 1, text: None, children: Vec::new(), bg: None, fg: None, sp: None, gravity: None, height: None, pad: [None, None, None, None] });
        self.objects.len() as u32
    }

    fn alloc_string(&mut self, s: String) -> u32 {
        let keep = s.clone();
        let mut f = BTreeMap::new();
        f.insert(0, str_hash(&s));
        self.objects.push(Obj { class: String::from("Ljava/lang/String;"), fields: f, arr: None, elem_slots: 1, text: Some(keep), children: Vec::new(), bg: None, fg: None, sp: None, gravity: None, height: None, pad: [None, None, None, None] });
        self.objects.len() as u32
    }

    fn instance_field(&self, handle: u32, fidx: u32) -> R<u32> {
        if handle == 0 {
            return Ok(0);
        }
        let o = self.objects.get(handle as usize - 1).ok_or(InterpErr::BadObject)?;
        Ok(o.fields.get(&fidx).copied().unwrap_or(0))
    }

    fn set_instance_field(&mut self, handle: u32, fidx: u32, v: u32) -> R<()> {
        if handle == 0 {
            return Ok(());
        }
        let o = self.objects.get_mut(handle as usize - 1).ok_or(InterpErr::BadObject)?;
        o.fields.insert(fidx, v);
        Ok(())
    }

    fn native_call(&mut self, m: &Method, recv: Option<u32>, args: &[u32], widths: &[u32]) -> R<u64> {
        let sig = alloc::format!("{};->{}{}", m.class.trim_end_matches(';'), m.name, m.shorty);
        let arg = |i: usize| -> R<u32> {
            let mut pos = 0usize;
            for (j, w) in widths.iter().enumerate() {
                if j == i {
                    return Ok(*args.get(pos).unwrap_or(&0));
                }
                pos += *w as usize;
            }
            Err(InterpErr::BadInvoke)
        };
        let this = recv.unwrap_or(0);
        macro_rules! log {
            ($($t:tt)*) => { self.native_log.push(alloc::format!($($t)*)); };
        }
        match sig.as_str() {
            "Ljava/lang/Math;->abs(I)I" => Ok((arg(0)? as i32).unsigned_abs() as u64),
            "Ljava/lang/Math;->max(II)I" => Ok(arg(0)?.max(arg(1)?) as u64),
            "Ljava/lang/Math;->min(II)I" => Ok(arg(0)?.min(arg(1)?) as u64),
            "Ljava/lang/Object;-><init>()V" | "Ljava/lang/Throwable;-><init>()V" => Ok(0),

            // ---- 最小 UI 桩：TextView / LinearLayout / Activity.setContentView ----
            "Landroid/widget/TextView;-><init>(Landroid/content/Context;)V"
            | "Landroid/widget/LinearLayout;-><init>(Landroid/content/Context;)V" => Ok(0),
            "Landroid/widget/TextView;->setText(Ljava/lang/CharSequence;)V" => {
                let t = self.text_of(arg(0)?)?;
                self.set_text(this, t)?;
                Ok(0)
            }
            // setText(int)：真实 APK 的文案几乎都来自资源表（R.string.x）
            "Landroid/widget/TextView;->setText(I)V" => {
                let id = arg(0)? as u32;
                let text = match self.res_text.as_ref().and_then(|f| f(id)) {
                    Some(t) => t,
                    None => {
                        self.native_log
                            .push(alloc::format!("setText(0x{:08x}): 资源表里没有该字符串", id));
                        return Ok(0);
                    }
                };
                self.native_log
                    .push(alloc::format!("setText(R.string 0x{:08x}) = {}", id, text));
                self.set_text(this, text)?;
                Ok(0)
            }
            "Landroid/widget/TextView;->getText()Ljava/lang/CharSequence;" => {
                let t = self.text_of(this)?;
                let h = self.alloc_string(t);
                Ok(h as u64)
            }
            "Landroid/widget/LinearLayout;->addView(Landroid/view/View;)V" => {
                let child = arg(0)?;
                if let Some(o) = self.objects.get_mut(this as usize - 1) {
                    o.children.push(child);
                }
                Ok(0)
            }
            // ---- Context / Looper / Handler：让真实 APK 的 onCreate 头几行能过 ----
            "Landroid/content/Context;->getSystemService(Ljava/lang/String;)Ljava/lang/Object;" => {
                let name = self.text_of(arg(0)?)?;
                let cls = match name.as_str() {
                    "layout_inflater" => "Landroid/view/LayoutInflater;",
                    "window" => "Landroid/view/WindowManager;",
                    "activity" => "Landroid/app/ActivityManager;",
                    _ => "Landroid/content/Context;",
                };
                let h = self.alloc_obj(String::from(cls));
                self.native_log
                    .push(alloc::format!("getSystemService(\"{}\") -> view#{}({})", name, h, type_short(cls)));
                Ok(h as u64)
            }
            "Landroid/app/Activity;->getApplicationContext()Landroid/content/Context;"
            | "Landroid/content/Context;->getApplicationContext()Landroid/content/Context;" => Ok(this as u64),
            "Landroid/app/Activity;->getBaseContext()Landroid/content/Context;" => Ok(this as u64),
            "Landroid/os/Looper;->getMainLooper()Landroid/os/Looper;" => {
                let h = self.alloc_obj(String::from("Landroid/os/Looper;"));
                self.native_log.push(alloc::format!("Looper.getMainLooper() -> view#{}", h));
                Ok(h as u64)
            }
            "Landroid/os/Looper;->myLooper()Landroid/os/Looper;" => {
                let h = self.alloc_obj(String::from("Landroid/os/Looper;"));
                Ok(h as u64)
            }
            "Landroid/os/Looper;->prepare()V" | "Landroid/os/Looper;->loop()V" => {
                self.native_log.push(String::from("Looper.prepare/loop: 主线程已就绪，忽略"));
                Ok(0)
            }
            "Landroid/os/Handler;-><init>()V" | "Landroid/os/Handler;-><init>(Landroid/os/Looper;)V" => Ok(0),
            "Landroid/os/Handler;->post(Ljava/lang/Runnable;)Z"
            | "Landroid/os/Handler;->postDelayed(Ljava/lang/Runnable;J)Z" => {
                let task = arg(0)?;
                self.native_log.push(alloc::format!("Handler.post -> runnable#{}（同步执行）", task));
                self.run_runnable(task);
                Ok(1)
            }
            "Landroid/app/Activity;->runOnUiThread(Ljava/lang/Runnable;)V" => {
                let task = arg(0)?;
                self.native_log.push(alloc::format!("runOnUiThread -> runnable#{}", task));
                self.run_runnable(task);
                Ok(0)
            }
            // ---- View 常用属性 ----
            "Landroid/view/View;->setVisibility(I)V" => {
                if let Some(o) = self.objects.get_mut(this as usize - 1) {
                    o.fields.insert(0x0F5E, arg(0)? as u32);
                }
                Ok(0)
            }
            "Landroid/view/View;->getVisibility()I" => Ok(self
                .objects
                .get(this as usize)
                .and_then(|o| o.fields.get(&0x0F5E).copied())
                .unwrap_or(0) as u64),
            "Landroid/view/View;->setEnabled(Z)V" | "Landroid/view/View;->setClickable(Z)V" => Ok(0),
            "Landroid/view/View;->setId(I)V" => {
                let id = arg(0)? as u32;
                if let Some(m) = self.views.get_mut(&this) {
                    m.id = id;
                }
                Ok(0)
            }
            "Landroid/view/View;->getId()I" => {
                Ok(self.views.get(&this).map(|m| m.id).unwrap_or(0) as u64)
            }
            "Landroid/view/View;->setBackgroundColor(I)V" => Ok(0),
            "Landroid/view/View;->invalidate()V" | "Landroid/view/View;->requestLayout()V" => Ok(0),
            "Landroid/view/View;->setOnClickListener(Landroid/view/View$OnClickListener;)V" => {
                let l = arg(0)?;
                match self.views.get_mut(&this) {
                    Some(m) => {
                        m.listener = l;
                        self.native_log.push(alloc::format!("setOnClickListener(view#{}, listener#{})", this, l));
                    }
                    None => {
                        self.native_log
                            .push(alloc::format!("setOnClickListener: 句柄 {} 不是视图，监听器丢弃", this));
                    }
                }
                Ok(0)
            }

            "Landroid/view/View;->findViewById(I)Landroid/view/View;"
            | "Landroid/app/Activity;->findViewById(I)Landroid/view/View;" => {
                let id = arg(0)? as u32;
                // Activity 自己有内容视图就用它；监听器/子控件调用时退回最近一次的根视图
                let root = match self.content_view(this) {
                    Some(r) if r != 0 => r,
                    _ => {
                        if self.root != 0 {
                            self.root
                        } else {
                            this
                        }
                    }
                };
                let found = self.find_view(root, id);
                match found {
                    Some(h) => {
                        self.native_log.push(alloc::format!("findViewById(#{:#010x}) -> view#{}", id, h));
                        Ok(h as u64)
                    }
                    None => {
                        self.native_log.push(alloc::format!("findViewById(#{:#010x}) -> null", id));
                        Ok(0)
                    }
                }
            }
            "Landroid/app/Activity;->setContentView(I)V" => {
                let resid = arg(0)? as u32;
                let node = match self.layouts.as_ref() {
                    Some(f) => f(resid),
                    None => None,
                };
                match node {
                    Some(n) => {
                        let h = self.build_ui(&n);
                        if let Some(o) = self.objects.get_mut(this as usize - 1) {
                            o.fields.insert(u32::MAX, h);
                        }
                        self.root = h;
                        self.native_log
                            .push(alloc::format!("setContentView(layout #{:#010x} -> view#{})", resid, h));
                        Ok(0)
                    }
                    None => {
                        self.native_log
                            .push(alloc::format!("setContentView(#{:#010x}): 无布局解析器或资源不存在", resid));
                        Ok(0)
                    }
                }
            }
            "Landroid/app/Activity;->setContentView(Landroid/view/View;)V" => {
                let v = arg(0)?;
                if let Some(o) = self.objects.get_mut(this as usize - 1) {
                    o.fields.insert(u32::MAX, v);
                }
                self.root = v;
                self.native_log.push(alloc::format!("setContentView(view#{})", v));
                Ok(0)
            }

            "Ljava/lang/StringBuilder;-><init>()V" => {
                self.set_text(this, String::new())?;
                Ok(0)
            }
            "Ljava/lang/StringBuilder;->append(I)Ljava/lang/StringBuilder;" => {
                let v = arg(0)? as i32;
                self.append_text(this, &alloc::format!("{}", v))?;
                log!("StringBuilder.append({}) -> this", v);
                Ok(this as u64)
            }
            "Ljava/lang/StringBuilder;->append(C)Ljava/lang/StringBuilder;" => {
                let c = char::from_u32(arg(0)? & 0xffff).unwrap_or('?');
                let mut buf = String::new();
                buf.push(c);
                self.append_text(this, &buf)?;
                Ok(this as u64)
            }
            "Ljava/lang/StringBuilder;->append(Ljava/lang/String;)Ljava/lang/StringBuilder;" => {
                let s2 = self.text_of(arg(0)?)?;
                self.append_text(this, &s2)?;
                log!("StringBuilder.append(\"{}\") -> this", s2);
                Ok(this as u64)
            }
            "Ljava/lang/StringBuilder;->toString()Ljava/lang/String;" => {
                let s2 = self.text_of(this)?;
                log!("StringBuilder.toString() = \"{}\"", s2);
                Ok(self.alloc_string(s2) as u64)
            }
            "Ljava/lang/StringBuilder;->length()I" => {
                let s2 = self.text_of(this)?;
                Ok(s2.chars().count() as u64)
            }

            "Ljava/lang/String;->length()I" => {
                let s2 = self.text_of(this)?;
                let n = s2.chars().count();
                log!("String.length(\"{}\") = {}", s2, n);
                Ok(n as u64)
            }
            "Ljava/lang/String;->charAt(I)C" => {
                let s2 = self.text_of(this)?;
                let i = arg(0)? as usize;
                Ok(s2.chars().nth(i).map(|c| c as u32).unwrap_or(0) as u64)
            }
            "Ljava/lang/String;->equals(Ljava/lang/Object;)Z" => {
                let a = self.text_of(this)?;
                let b = self.text_of(arg(0)?)?;
                Ok(if a == b { 1 } else { 0 })
            }

            "Ljava/lang/Integer;->parseInt(Ljava/lang/String;)I" => {
                let s2 = self.text_of(arg(0)?)?;
                let v: i32 = s2.trim().parse().unwrap_or(0);
                log!("Integer.parseInt(\"{}\") = {}", s2, v);
                Ok(v as u32 as u64)
            }
            "Ljava/lang/Integer;->toString(I)Ljava/lang/String;" => {
                let v = arg(0)? as i32;
                let s2 = alloc::format!("{}", v);
                log!("Integer.toString({}) = \"{}\"", v, s2);
                Ok(self.alloc_string(s2) as u64)
            }
            "Ljava/lang/Integer;->valueOf(I)Ljava/lang/Integer;" => {
                let v = arg(0)?;
                let h = self.alloc_obj(String::from("Ljava/lang/Integer;"));
                self.set_instance_field(h, 0, v)?;
                Ok(h as u64)
            }
            "Ljava/lang/Integer;->intValue()I" => Ok(self.instance_field(this, 0)? as u64),
            _ => Err(InterpErr::NoSuchMethod),
        }
    }

    fn text_of(&self, h: u32) -> R<String> {
        if h == 0 {
            // setText(null) 在 Android 里合法：等价于置空
            return Ok(String::new());
        }
        let o = self.objects.get(h as usize - 1).ok_or(InterpErr::BadObject)?;
        Ok(o.text.clone().unwrap_or_default())
    }

    fn set_text(&mut self, h: u32, t: String) -> R<()> {
        if h == 0 {
            // 控件为空（例如 findViewById 没命中）：按 Android 的宽容语义吞掉，不崩
            self.native_log.push(String::from("setText(null): 忽略"));
            return Ok(());
        }
        let o = self.objects.get_mut(h as usize - 1).ok_or(InterpErr::BadObject)?;
        o.text = Some(t);
        Ok(())
    }

    fn append_text(&mut self, h: u32, t: &str) -> R<()> {
        if h == 0 {
            return Err(InterpErr::BadObject);
        }
        let o = self.objects.get_mut(h as usize - 1).ok_or(InterpErr::BadObject)?;
        let buf = o.text.get_or_insert_with(String::new);
        buf.push_str(t);
        Ok(())
    }

    /// 启动一个 Activity：造实例 -> onCreate(Bundle=null) -> 有 onResume 再调
    pub fn launch_activity(&mut self, class: &str) -> R<Vec<String>> {
        let mut oncreate = None;
        let mut onresume = None;
        for (i, d) in self.dexs.iter().enumerate() {
            for m in &d.methods {
                let class_ok = m.class == class
                    || (!class.starts_with('L')
                        && m.class.starts_with('L')
                        && type_short(&m.class) == class);
                if !class_ok {
                    continue;
                }
                if m.name == "onCreate" && m.shorty == "(Landroid/os/Bundle;)V" {
                    oncreate = Some((i, m.idx));
                }
                if m.name == "onResume" && m.shorty == "()V" {
                    onresume = Some((i, m.idx));
                }
            }
        }
        let (cdex, mid) = oncreate.ok_or(InterpErr::NoSuchMethod)?;
        self.native_log.clear();
        let cls = self.dex_at(cdex).method(mid).unwrap().class.clone();
        let obj = self.alloc_obj(cls.clone());
        let mut out: Vec<String> = Vec::new();
        out.push(alloc::format!("{}: 造实例 v0 = this（对象句柄 {}）", cls, obj));
        out.push(String::from("onCreate(Landroid/os/Bundle;)V <- savedInstanceState = null"));
        self.invoke_full(cdex, mid, Some(obj), &[0], true)?;
        out.push(String::from("onCreate 返回 void"));
        if let Some((rdex, rm)) = onresume {
            out.push(String::from("onResume()V"));
            self.invoke_full(rdex, rm, Some(obj), &[], true)?;
        } else {
            out.push(String::from("（没有 onResume，跳过）"));
        }
        if let Some(h) = self
            .objects
            .get(obj as usize - 1)
            .and_then(|o| o.fields.get(&u32::MAX).copied())
        {
            out.push(String::from("界面树（setContentView 结果）:"));
            self.render_view(h, 1, &mut out);
        } else {
            out.push(String::from("界面树: 未调用 setContentView"));
        }
        for l in &self.native_log {
            out.push(alloc::format!("  [native] {}", l));
        }
        Ok(out)
    }

    /// 取 Activity 的 content view 句柄（None 表示没调用 setContentView）
    pub fn content_view(&self, activity: u32) -> Option<u32> {
        self.objects
            .get(activity as usize - 1)
            .and_then(|o| o.fields.get(&u32::MAX).copied())
    }

    /// 视图树 -> JSON（给外部渲染器用）
    pub fn ui_json(&self, h: u32) -> String {
        let mut out = String::new();
        self.ui_json_into(h, &mut out);
        out
    }

    fn ui_json_into(&self, h: u32, out: &mut String) {
        let Some(o) = self.objects.get(h as usize - 1) else {
            out.push_str("{\"type\":\"?\",\"children\":[]}");
            return;
        };
        let ty = type_short(&o.class);
        out.push_str(&alloc::format!("{{\"type\":\"{}\",\"text\":", json_escape(ty)));
        match o.text.as_deref() {
            Some(t) => out.push_str(&alloc::format!("\"{}\"", json_escape(t))),
            None => out.push_str("null"),
        }
        match o.bg.as_deref() {
            Some(b) => out.push_str(&alloc::format!(",\"bg\":\"{}\"", json_escape(b))),
            None => out.push_str(",\"bg\":null"),
        }
        match o.fg.as_deref() {
            Some(c) => out.push_str(&alloc::format!(",\"fg\":\"{}\"", json_escape(c))),
            None => out.push_str(",\"fg\":null"),
        }
        match o.sp {
            Some(v) => out.push_str(&alloc::format!(",\"sp\":{}", v)),
            None => out.push_str(",\"sp\":null"),
        }
        match o.gravity.as_deref() {
            Some(g) => out.push_str(&alloc::format!(",\"gravity\":\"{}\"", json_escape(g))),
            None => out.push_str(",\"gravity\":null"),
        }
        match o.height {
            Some(v) => out.push_str(&alloc::format!(",\"h\":{}", v)),
            None => out.push_str(",\"h\":null"),
        }
        out.push_str(",\"pad\":[");
        for (i, v) in o.pad.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            match v {
                Some(x) => out.push_str(&alloc::format!("{}", x)),
                None => out.push_str("null"),
            }
        }
        out.push(']');
        out.push_str(",\"children\":[");
        for (i, c) in o.children.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            self.ui_json_into(*c, out);
        }
        out.push_str("]}");
    }

    /// 把视图句柄渲染成缩进文本树（演示用，只认 class + text + children）
    fn render_view(&self, h: u32, depth: usize, out: &mut Vec<String>) {
        let pad = "  ".repeat(depth);
        let Some(o) = self.objects.get(h as usize - 1) else {
            out.push(alloc::format!("{}<无效句柄 {}>", pad, h));
            return;
        };
        let name = type_short(&o.class);
        match o.text.as_deref() {
            Some(t) if !t.is_empty() => out.push(alloc::format!("{}{} \"{}\"", pad, name, t)),
            _ => out.push(alloc::format!("{}{}", pad, name)),
        }
        for c in &o.children {
            self.render_view(*c, depth + 1, out);
        }
    }
}

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c => o.push(c),
        }
    }
    o
}

impl<'a> Interp<'a> {
    /// 跑完生命周期后返回 content view 的 JSON 树（没 setContentView 返回 null）
    pub fn launch_ui_json(&mut self, class: &str) -> R<String> {
        let _ = self.launch_activity(class)?;
        match self.content_view(1) {
            Some(h) => Ok(self.ui_json(h)),
            None => Ok(String::from("null")),
        }
    }

    /// 调用轨迹（调试）
    pub fn trace_log(&self) -> Vec<String> {
        self.frames
            .iter()
            .map(|f| {
                let m = self.dex_at(f.dex as usize).method(f.mid).unwrap();
                m.signature()
            })
            .collect()
    }
}

// ---- 解码辅助 ----

fn word(d: &[u8], pc: usize) -> R<u16> {
    if pc + 2 > d.len() {
        return Err(InterpErr::BadCode);
    }
    Ok(u16::from_le_bytes([d[pc], d[pc + 1]]))
}

fn i32_at(d: &[u8], pc: usize) -> R<i32> {
    if pc + 4 > d.len() {
        return Err(InterpErr::BadCode);
    }
    Ok(i32::from_le_bytes([d[pc], d[pc + 1], d[pc + 2], d[pc + 3]]))
}

fn u32_at(d: &[u8], pc: usize) -> R<u32> {
    Ok(i32_at(d, pc)? as u32)
}

fn u64_at(d: &[u8], pc: usize) -> R<u64> {
    if pc + 8 > d.len() {
        return Err(InterpErr::BadCode);
    }
    let mut b = [0u8; 8];
    b.copy_from_slice(&d[pc..pc + 8]);
    Ok(u64::from_le_bytes(b))
}

fn param_widths(params: &[String]) -> Vec<u32> {
    params
        .iter()
        .map(|p| if p.starts_with('J') || p.starts_with('D') { 2 } else { 1 })
        .collect()
}

fn binop_int(op: u8, x: i32, y: i32) -> R<i32> {
    Ok(match op {
        0x90 => x.wrapping_add(y),
        0x91 => x.wrapping_sub(y),
        0x92 => x.wrapping_mul(y),
        0x93 => if y == 0 { 0 } else { x.wrapping_div(y) },
        0x94 => if y == 0 { 0 } else { x.wrapping_rem(y) },
        0x95 => x & y,
        0x96 => x | y,
        0x97 => x ^ y,
        0x98 => x.wrapping_shl(y as u32 & 31),
        0x99 => x.wrapping_shr(y as u32 & 31),
        0x9a => ((x as u32).wrapping_shr(y as u32 & 31)) as i32,
        _ => return Err(InterpErr::UnsupportedOp(op)),
    })
}

fn binop_int_2addr(op: u8, x: i32, y: i32) -> R<i32> {
    Ok(match op {
        0xb0 => x.wrapping_add(y),
        0xb1 => x.wrapping_sub(y),
        0xb2 => x.wrapping_mul(y),
        0xb3 => if y == 0 { 0 } else { x.wrapping_div(y) },
        0xb4 => if y == 0 { 0 } else { x.wrapping_rem(y) },
        0xb5 => x & y,
        0xb6 => x | y,
        0xb7 => x ^ y,
        0xb8 => x.wrapping_shl(y as u32 & 31),
        0xb9 => x.wrapping_shr(y as u32 & 31),
        0xba => ((x as u32).wrapping_shr(y as u32 & 31)) as i32,
        _ => return Err(InterpErr::UnsupportedOp(op)),
    })
}

fn binop_lit16(op: u8, x: i32, lit: i32) -> R<i32> {
    Ok(match op {
        0xd0 => x.wrapping_add(lit),
        0xd1 => lit.wrapping_sub(x),
        0xd2 => x.wrapping_mul(lit),
        0xd3 => if lit == 0 { 0 } else { x.wrapping_div(lit) },
        0xd4 => if lit == 0 { 0 } else { x.wrapping_rem(lit) },
        0xd5 => x & lit,
        0xd6 => x | lit,
        0xd7 => x ^ lit,
        _ => return Err(InterpErr::UnsupportedOp(op)),
    })
}

fn binop_lit8(op: u8, x: i32, lit: i32) -> R<i32> {
    Ok(match op {
        0xd8 => x.wrapping_add(lit),
        0xd9 => lit.wrapping_sub(x),
        0xda => x.wrapping_mul(lit),
        0xdb => if lit == 0 { 0 } else { x.wrapping_div(lit) },
        0xdc => if lit == 0 { 0 } else { x.wrapping_rem(lit) },
        0xdd => x & lit,
        0xde => x | lit,
        0xdf => x ^ lit,
        0xe0 => x.wrapping_shl(lit as u32 & 31),
        0xe1 => x.wrapping_shr(lit as u32 & 31),
        0xe2 => ((x as u32).wrapping_shr(lit as u32 & 31)) as i32,
        _ => return Err(InterpErr::UnsupportedOp(op)),
    })
}

fn binop_long(op: u8, x: i64, y: i64) -> R<i64> {
    Ok(match op {
        0x9b => x.wrapping_add(y),
        0x9c => x.wrapping_sub(y),
        0x9d => x.wrapping_mul(y),
        0x9e => if y == 0 { 0 } else { x.wrapping_div(y) },
        0x9f => if y == 0 { 0 } else { x.wrapping_rem(y) },
        0xa0 => x & y,
        0xa1 => x | y,
        0xa2 => x ^ y,
        0xa3 => x.wrapping_shl(y as u32 & 63),
        0xa4 => x.wrapping_shr(y as u32 & 63),
        0xa5 => ((x as u64).wrapping_shr(y as u32 & 63)) as i64,
        _ => return Err(InterpErr::UnsupportedOp(op)),
    })
}

fn binop_long_2addr(op: u8, x: i64, y: i64) -> R<i64> {
    Ok(match op {
        0xbb => x.wrapping_add(y),
        0xbc => x.wrapping_sub(y),
        0xbd => x.wrapping_mul(y),
        0xbe => if y == 0 { 0 } else { x.wrapping_div(y) },
        0xbf => if y == 0 { 0 } else { x.wrapping_rem(y) },
        0xc0 => x & y,
        0xc1 => x | y,
        0xc2 => x ^ y,
        0xc3 => x.wrapping_shl(y as u32 & 63),
        0xc4 => x.wrapping_shr(y as u32 & 63),
        0xc5 => ((x as u64).wrapping_shr(y as u32 & 63)) as i64,
        _ => return Err(InterpErr::UnsupportedOp(op)),
    })
}

fn binop_float(op: u8, x: f32, y: f32) -> f32 {
    match op {
        0xa6 => x + y,
        0xa7 => x - y,
        0xa8 => x * y,
        0xa9 => x / y,
        0xaa => x % y,
        _ => f32::NAN,
    }
}

fn str_hash(s: &str) -> u32 {
    let mut h: u32 = 0;
    for b in s.bytes() {
        h = h.wrapping_mul(31).wrapping_add(b as u32);
    }
    h
}
