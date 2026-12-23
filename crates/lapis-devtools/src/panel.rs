//! The development panel: experiment overrides, debug switches, and the paths
//! of the development build's files.

use gpui::{App, Context, IntoElement, Render, SharedString, Window, div, prelude::*};
use lapis_experiments::Source;
use lapis_ui::{
    ActiveExperiments, ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, Toggle,
    component_meta,
};

use crate::{DevTools, FLAG_COMPONENT_OUTLINES, FLAG_FRAME_LOG};

static META: ComponentMeta = component_meta!("DevPanel");

pub(crate) struct DevPanel;

impl Render for DevPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::begin_frame(window, cx);
        let theme = cx.theme();
        let experiments = &cx.global::<ActiveExperiments>().0;
        let dev = cx.global::<DevTools>();

        let heading = |text: &'static str| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(text)
        };
        let note = |text: SharedString| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(text)
        };

        let cards = experiments.registry().iter().map(|experiment| {
            let (active, source) = experiments.active(experiment);
            let overridden = source == Source::Override;
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(theme.radius_md)
                .bg(theme.raised)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(experiment.title)
                        .child(
                            div()
                                .text_size(theme.text_small)
                                .text_color(if overridden {
                                    theme.accent
                                } else {
                                    theme.text_secondary
                                })
                                .child(if overridden { "已覆盖" } else { "默认" }),
                        ),
                )
                .child(note(experiment.description.into()))
                .child(
                    div().flex().flex_wrap().gap_2().children(
                        experiment
                            .treatments
                            .iter()
                            .enumerate()
                            .map(|(index, treatment)| {
                                let (experiment_id, treatment_id) = (experiment.id, treatment.id);
                                Button::new(
                                    SharedString::from(format!("{experiment_id}/{treatment_id}")),
                                    treatment.label,
                                )
                                .selected(index == active)
                                .on_click(move |_, _, cx| {
                                    set_treatment(cx, experiment_id, index, treatment_id)
                                })
                            }),
                    ),
                )
                .child(note(
                    format!(
                        "{} · 创建 {} · 复查 {} · 删除条件：{}",
                        experiment.id,
                        experiment.created,
                        experiment.review_by,
                        experiment.remove_when
                    )
                    .into(),
                ))
        });

        let choices = dev.choices.iter().enumerate().map(|(position, choice)| {
            let current = (choice.current)(cx);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(theme.radius_md)
                .bg(theme.raised)
                .child(choice.title)
                .child(note(choice.note.into()))
                .child(
                    div().flex().flex_wrap().gap_2().children(
                        choice
                            .options
                            .iter()
                            .enumerate()
                            .map(|(index, (id, name))| {
                                Button::new(
                                    SharedString::from(format!("{}/{id}", choice.id)),
                                    *name,
                                )
                                .selected(index == current)
                                .on_click(move |_, _, cx| crate::choose(cx, position, index))
                            }),
                    ),
                )
        });
        let switch = |flag: &'static str, title: &'static str, text: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .p_3()
                .rounded(theme.radius_md)
                .bg(theme.raised)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(title)
                        .child(note(text.into())),
                )
                .child(
                    Toggle::new(flag, dev.state.flag(flag)).on_change(move |next, _, cx| {
                        let dev = cx.global_mut::<DevTools>();
                        dev.state.flags.insert(flag.into(), next);
                        dev.save_state();
                        cx.refresh_windows();
                    }),
                )
        };
        let root = div()
            .id("dev-panel")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme.window)
            .text_color(theme.text)
            .text_size(theme.text_body)
            .font(theme.font())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading("实验"))
                    .child(
                        Button::new("reset-experiments", "全部恢复默认")
                            .variant(ButtonVariant::Ghost)
                            .disabled(!experiments.has_overrides())
                            .on_click(|_, _, cx| {
                                update_experiments(cx, |experiments| experiments.clear_overrides());
                            }),
                    ),
            )
            .children(cards)
            .child(heading("模拟数据和外观"))
            .children(choices)
            .child(heading("调试开关"))
            .child(switch(
                FLAG_COMPONENT_OUTLINES,
                "组件边框",
                "显示所有已标记组件的边框",
            ))
            .child(switch(
                FLAG_FRAME_LOG,
                "记录帧间隔",
                "每次动画或滚动停止后，把帧间隔的中位数、95% 分位数和最大值输出到标准输出。重启后，窗口在后台也会全速绘制",
            ))
            .child(
                Button::new("exercise", "滚动当前页面并测量")
                    .disabled(!dev.state.flag(FLAG_FRAME_LOG))
                    .on_click(|_, _, cx| crate::frame_log::exercise(cx)),
            )
            .child(heading("状态"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded(theme.radius_md)
                    .bg(theme.raised)
                    .child(note(dev.info.app.clone().into()))
                    .child(note(format!("源码：{}", dev.info.source_root).into()))
                    .child(note(format!("开发数据：{}", dev.dir.display()).into()))
                    .child(note(
                        format!(
                            "当前页面：{}",
                            dev.state.route.as_deref().unwrap_or("（未记录）")
                        )
                        .into(),
                    )),
            );
        ComponentUse::new(&META).tag(root)
    }
}

fn set_treatment(cx: &mut App, experiment: &'static str, index: usize, treatment: &'static str) {
    update_experiments(cx, |experiments| {
        // The first treatment is the default, so selecting it removes the
        // override.
        if index == 0 {
            experiments.clear_override(experiment);
        } else if let Err(err) = experiments.set_override(experiment, treatment) {
            eprintln!("lapis dev: {err}");
        }
    });
}

fn update_experiments(cx: &mut App, change: impl FnOnce(&mut lapis_experiments::Experiments)) {
    cx.update_global::<ActiveExperiments, _>(|experiments, _| {
        change(&mut experiments.0);
        if let Err(err) = experiments.0.save() {
            eprintln!("lapis dev: cannot save the experiment overrides: {err}");
        }
    });
    cx.refresh_windows();
}
