//! The development panel: experiment overrides, debug switches, and where the
//! development build keeps its files.

use gpui::{App, Context, IntoElement, Render, SharedString, Window, div, prelude::*};
use lapis_experiments::Source;
use lapis_ui::{
    ActiveExperiments, ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, Toggle,
    component_meta,
};

use crate::{DevTools, FLAG_COMPONENT_OUTLINES};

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
                .text_color(theme.text_muted)
                .child(text)
        };
        let note = |text: SharedString| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_muted)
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
                .rounded(theme.radius_medium)
                .bg(theme.surface)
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
                                    theme.text_muted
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

        let outlines = dev.state.flag(FLAG_COMPONENT_OUTLINES);
        let root = div()
            .id("dev-panel")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(theme.text_body)
            .font_family(theme.font_family)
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
            .child(heading("调试开关"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .rounded(theme.radius_medium)
                    .bg(theme.surface)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child("组件边框")
                            .child(note("给每个带标识的组件画出边界".into())),
                    )
                    .child(
                        Toggle::new("component-outlines", outlines).on_change(|next, _, cx| {
                            let dev = cx.global_mut::<DevTools>();
                            dev.state.flags.insert(FLAG_COMPONENT_OUTLINES.into(), next);
                            dev.save_state();
                            cx.refresh_windows();
                        }),
                    ),
            )
            .child(heading("状态"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded(theme.radius_medium)
                    .bg(theme.surface)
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
        // The first treatment is the default: choosing it removes the override.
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
