use diag_model::{
    HardwareNodeKind, HardwareSensorNode, SensorCategory, SensorGroup, SensorIssue, SensorRow,
    SensorSourceTier,
};

pub(super) struct Rows {
    node: HardwareSensorNode,
    prefix: String,
    tier: SensorSourceTier,
}

impl Rows {
    pub fn new(
        prefix: impl Into<String>,
        kind: HardwareNodeKind,
        name: &str,
        subtitle: Option<String>,
        tier: SensorSourceTier,
    ) -> Self {
        let prefix = prefix.into();
        Self {
            node: HardwareSensorNode {
                id: format!("node.{prefix}"),
                kind,
                name: name.to_owned(),
                subtitle,
                groups: Vec::new(),
            },
            prefix,
            tier,
        }
    }
    pub fn user_mode(&mut self) {
        self.tier = SensorSourceTier::UserMode;
    }
    pub fn finish(self) -> HardwareSensorNode {
        self.node
    }
    pub fn push(
        &mut self,
        group: SensorCategory,
        key: &str,
        label: &str,
        unit: &str,
        value: Option<f64>,
    ) -> &mut SensorRow {
        let groups = &mut self.node.groups;
        let i = groups
            .iter()
            .position(|g| g.category == group)
            .unwrap_or_else(|| {
                groups.push(SensorGroup {
                    category: group,
                    rows: Vec::new(),
                });
                groups.len() - 1
            });
        let rows = &mut groups[i].rows;
        let index = rows.len();
        let supplied = value.is_some();
        let value = value.filter(|v| {
            v.is_finite()
                && match unit {
                    "°C" => (1.0..=135.).contains(v) && *v != 127.,
                    // A successful GPU tachometer query can explicitly return
                    // zero. A bare Super I/O register at zero is ambiguous.
                    "RPM" => {
                        (self.node.kind == HardwareNodeKind::Gpu && *v == 0.)
                            || (100.0..=15000.).contains(v)
                    }
                    "MHz" | "V" => *v > 0.,
                    "%" if key != "load.performance" => (0.0..=100.).contains(v),
                    _ => *v >= 0.,
                }
        });
        rows.push(SensorRow {
            id: format!("{}.{key}", self.prefix),
            label: label.into(),
            unit: unit.into(),
            value,
            issue: (supplied && value.is_none()).then_some(SensorIssue::InvalidReading),
            min: None,
            max: None,
            decimals: match unit {
                "V" => 3,
                "MHz" | "RPM" | "h" | "lanes" | "" => 0,
                "GB" => 2,
                _ => 1,
            },
            source_tier: self.tier,
            is_alert: false,
        });
        &mut rows[index]
    }
    pub fn temp(
        &mut self,
        key: &str,
        label: &str,
        value: Option<f64>,
        alert_c: f64,
    ) -> &mut SensorRow {
        let row = self.push(SensorCategory::Temperatures, key, label, "°C", value);
        row.is_alert = row.value.is_some_and(|v| v >= alert_c);
        row
    }
}
