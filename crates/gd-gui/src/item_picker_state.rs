use std::sync::{
    Arc,
    mpsc::{self, Receiver, TryRecvError},
};

use gd_app::LoadedModel;
use gd_model::build_spec::Build;
use gd_model::items::Slot;

use super::{ItemLayer, ItemPickerLocator, item_picker_candidates};

struct PickerRequest {
    model: Arc<LoadedModel>,
    build: Build,
    slot: Slot,
    layer: ItemLayer,
}

impl PickerRequest {
    fn matches(
        &self,
        model: &Arc<LoadedModel>,
        build: &Build,
        slot: Slot,
        layer: ItemLayer,
    ) -> bool {
        Arc::ptr_eq(&self.model, model)
            && self.build == *build
            && self.slot == slot
            && self.layer == layer
    }
}

#[derive(Default)]
pub(super) struct ItemPickerState {
    lifecycle: PickerLifecycle,
}

#[derive(Default)]
enum PickerLifecycle {
    #[default]
    Idle,
    Loading {
        request: PickerRequest,
        receiver: Receiver<Vec<ItemPickerLocator>>,
    },
    Ready {
        request: PickerRequest,
        choices: Vec<ItemPickerLocator>,
    },
    Failed {
        request: PickerRequest,
    },
}

pub(super) enum ItemPickerView {
    Loading,
    WaitingForPreviousScan,
    Ready(Vec<ItemPickerLocator>),
    Failed,
}

impl ItemPickerState {
    pub(super) fn ensure(
        &mut self,
        model: &Arc<LoadedModel>,
        build: &Build,
        slot: Slot,
        layer: ItemLayer,
    ) -> ItemPickerView {
        match &self.lifecycle {
            PickerLifecycle::Loading { request, .. } => {
                return if request.matches(model, build, slot, layer) {
                    ItemPickerView::Loading
                } else {
                    ItemPickerView::WaitingForPreviousScan
                };
            }
            PickerLifecycle::Ready { request, choices }
                if request.matches(model, build, slot, layer) =>
            {
                return ItemPickerView::Ready(choices.clone());
            }
            PickerLifecycle::Failed { request } if request.matches(model, build, slot, layer) => {
                return ItemPickerView::Failed;
            }
            _ => {}
        }

        let request = PickerRequest {
            model: Arc::clone(model),
            build: build.clone(),
            slot,
            layer,
        };
        let worker_model = Arc::clone(model);
        let worker_build = build.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let choices = item_picker_candidates(&worker_model, &worker_build, slot, layer);
            let _ = sender.send(choices);
        });
        self.lifecycle = PickerLifecycle::Loading { request, receiver };
        ItemPickerView::Loading
    }

    pub(super) fn poll(&mut self, current: Option<(&Arc<LoadedModel>, &Build, Slot, ItemLayer)>) {
        let received = match &self.lifecycle {
            PickerLifecycle::Loading { receiver, .. } => match receiver.try_recv() {
                Ok(choices) => Some(choices),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
            },
            _ => return,
        };
        let PickerLifecycle::Loading { request, .. } = std::mem::take(&mut self.lifecycle) else {
            unreachable!();
        };
        if current
            .is_some_and(|(model, build, slot, layer)| request.matches(model, build, slot, layer))
        {
            self.lifecycle = match received {
                Some(choices) => PickerLifecycle::Ready { request, choices },
                None => PickerLifecycle::Failed { request },
            };
        }
    }

    pub(super) fn retry(&mut self) {
        if matches!(self.lifecycle, PickerLifecycle::Failed { .. }) {
            self.lifecycle = PickerLifecycle::Idle;
        }
    }

    pub(super) fn is_loading(&self) -> bool {
        matches!(self.lifecycle, PickerLifecycle::Loading { .. })
    }
}
