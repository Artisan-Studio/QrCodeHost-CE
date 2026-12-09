//! # qr-mod-dashboard
//!
//! `GET /` (authenticated): four info boxes (total / dynamic / static QR
//! codes, total scans) and two 7-day charts, from
//! `QrcodeRepository::stats(ctx, today_utc)`. Port of `index.php`.
//!
//! Chart data reaches the browser as a `<script type="application/json">`
//! block that a small static script parses; no data is ever interpolated
//! into executable JS. Chart.js 2.x is served from
//! `/plugins/chart.js/Chart.min.js`.

use axum::extract::State;
use axum::routing::get;
use axum::Router;
use maud::{html, Markup, PreEscaped};
use qr_core::DashboardStats;
use qr_web::{AppState, Module, NavEntry, PageContext, WebResult};

#[derive(Default)]
pub struct DashboardModule;

impl Module for DashboardModule {
    fn name(&self) -> &'static str {
        "dashboard"
    }

    fn routes(&self) -> Router<AppState> {
        Router::new().route("/", get(index))
    }

    fn nav(&self) -> Vec<NavEntry> {
        vec![NavEntry::new("Dashboard", "/")
            .icon("fa-tachometer-alt")
            .order(0)]
    }
}

async fn index(page: PageContext, State(state): State<AppState>) -> WebResult<Markup> {
    let today = chrono::Utc::now().date_naive();
    let stats = state.qrcodes.stats(&page.auth.ctx, today).await?;
    Ok(page.render("Dashboard", view(&stats)))
}

/// Chart payload as JSON, safe to embed in a `<script type="application/json">`
/// element (`<`, `>`, `&` are \u-escaped so `</script>` can never appear).
pub fn chart_json(stats: &DashboardStats) -> String {
    let labels: Vec<String> = stats
        .last_7_days
        .iter()
        .map(|d| d.day.format("%Y-%m-%d").to_string())
        .collect();
    let v = serde_json::json!({
        "labels": labels,
        "dynamic": stats.last_7_days.iter().map(|d| d.dynamic_created).collect::<Vec<_>>(),
        "static": stats.last_7_days.iter().map(|d| d.static_created).collect::<Vec<_>>(),
        "scans": stats.last_7_days.iter().map(|d| d.scans).collect::<Vec<_>>(),
    });
    v.to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

fn info_box(color: &str, icon: &str, label: &str, value: u64) -> Markup {
    html! {
        div class="col-12 col-sm-6 col-md-3" {
            div class={"info-box mb-3 " (color)} {
                span class="info-box-icon" { i class=(icon) {} }
                div class="info-box-content" {
                    span class="info-box-text" { (label) }
                    span class="info-box-number" { (value) }
                }
            }
        }
    }
}

fn view(stats: &DashboardStats) -> Markup {
    let created_total: u64 = stats
        .last_7_days
        .iter()
        .map(|d| d.dynamic_created + d.static_created)
        .sum();
    html! {
        div class="row" {
            (info_box("bg-warning", "fa fa-qrcode", "Total qr codes", stats.total))
            (info_box("bg-success", "fa fa-qrcode", "Dynamic Qr codes", stats.dynamic))
            div class="clearfix hidden-md-up" {}
            (info_box("bg-danger", "fa fa-qrcode", "Static QR codes", stats.r#static))
            (info_box("bg-info", "fas fa-chart-line", "Total Scans", stats.total_scans))
        }
        div class="row" {
            div class="col-md-6" {
                div class="card card-primary" {
                    div class="card-header" {
                        h3 class="card-title" { "Qr codes created in the last week" }
                        div class="card-tools" {
                            button type="button" class="btn btn-tool" data-card-widget="collapse" { i class="fas fa-minus" {} }
                        }
                    }
                    div class="card-body" {
                        div class="d-flex" {
                            p class="d-flex flex-column" {
                                span class="text-bold text-lg" id="created-total" { (created_total) }
                                span { "Total qr code created" }
                            }
                        }
                        div class="position-relative mb-4" {
                            canvas id="created-chart" height="200" style="display: block; height: 200px; width: 100%;" {}
                        }
                        div class="d-flex flex-row justify-content-end" {
                            span class="mr-2" { i class="fas fa-square text-primary" {} " Dynamic" }
                            span { i class="fas fa-square text-gray" {} " Static" }
                        }
                    }
                }
            }
            div class="col-md-6" {
                section class="connectedSortable" {
                    div class="card bg-gradient-info" {
                        div class="card-header border-0" {
                            h3 class="card-title" { i class="fas fa-th mr-1" {} " Scan Graph" }
                            div class="card-tools" {
                                button type="button" class="btn bg-info btn-sm" data-card-widget="collapse" { i class="fas fa-minus" {} }
                            }
                        }
                        div class="card-body" {
                            canvas class="chart" id="scan-chart" style="min-height: 250px; height: 250px; max-height: 250px; max-width: 100%;" {}
                        }
                    }
                }
            }
        }
        script type="application/json" id="dashboard-data" { (PreEscaped(chart_json(stats))) }
        script src="/plugins/chart.js/Chart.min.js" {}
        script { (PreEscaped(CHART_JS)) }
    }
}

/// Static (data-free) chart setup, ported from `index.php` (Chart.js 2.x
/// options). Reads its data from `#dashboard-data`.
const CHART_JS: &str = r##"
document.addEventListener('DOMContentLoaded', function () {
  'use strict';
  if (typeof Chart === 'undefined') { return; }
  var el = document.getElementById('dashboard-data');
  if (!el) { return; }
  var d = JSON.parse(el.textContent);
  var ticksStyle = { fontColor: '#495057', fontStyle: 'bold' };
  var created = document.getElementById('created-chart');
  if (created) {
    new Chart(created, {
      data: {
        labels: d.labels,
        datasets: [
          { type: 'line', data: d.dynamic, backgroundColor: 'transparent', borderColor: '#007bff',
            pointBorderColor: '#007bff', pointBackgroundColor: '#007bff', fill: false },
          { type: 'line', data: d.static, backgroundColor: 'transparent', borderColor: '#ced4da',
            pointBorderColor: '#ced4da', pointBackgroundColor: '#ced4da', fill: false }
        ]
      },
      options: {
        maintainAspectRatio: false,
        tooltips: { mode: 'index', intersect: true },
        hover: { mode: 'index', intersect: true },
        legend: { display: false },
        scales: {
          yAxes: [{
            gridLines: { display: true, lineWidth: '4px', color: 'rgba(0, 0, 0, .2)', zeroLineColor: 'transparent' },
            ticks: { beginAtZero: true, suggestedMax: 10, fontColor: ticksStyle.fontColor, fontStyle: ticksStyle.fontStyle }
          }],
          xAxes: [{ display: true, gridLines: { display: false }, ticks: ticksStyle }]
        }
      }
    });
  }
  var scan = document.getElementById('scan-chart');
  if (scan) {
    new Chart(scan.getContext('2d'), {
      type: 'line',
      data: {
        labels: d.labels,
        datasets: [{ label: 'Scan', fill: false, borderWidth: 2, lineTension: 0, spanGaps: true,
          borderColor: '#efefef', pointRadius: 3, pointHoverRadius: 7, pointColor: '#efefef',
          pointBackgroundColor: '#efefef', data: d.scans }]
      },
      options: {
        maintainAspectRatio: false, responsive: true, legend: { display: false },
        scales: {
          xAxes: [{ ticks: { fontColor: '#efefef' }, gridLines: { display: false, color: '#efefef', drawBorder: false } }],
          yAxes: [{ ticks: { stepSize: 2, fontColor: '#efefef', suggestedMax: 30 },
            gridLines: { display: true, color: '#efefef', drawBorder: false } }]
        }
      }
    });
  }
});
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use qr_core::DayCount;

    fn stats() -> DashboardStats {
        let d0 = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        DashboardStats {
            total: 5,
            dynamic: 3,
            r#static: 2,
            total_scans: 42,
            last_7_days: (0..7)
                .map(|i| DayCount {
                    day: d0 + chrono::Duration::days(i),
                    dynamic_created: i as u64,
                    static_created: 1,
                    scans: 2 * i as u64,
                })
                .collect(),
        }
    }

    #[test]
    fn json_is_parseable_and_script_safe() {
        let j = chart_json(&stats());
        let v: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert_eq!(v["labels"][0], "2026-01-01");
        assert_eq!(v["dynamic"][6], 6);
        assert_eq!(v["scans"][3], 6);
        assert!(!j.contains('<'));
    }

    #[test]
    fn view_shows_totals() {
        let h = view(&stats()).into_string();
        assert!(h.contains("Total qr codes") && h.contains(">42<"));
        assert!(h.contains(r#"id="created-chart""#) && h.contains(r#"id="scan-chart""#));
        assert!(h.contains(r#"<script type="application/json" id="dashboard-data">"#));
        // created total = sum(i)+7 = 21+7
        assert!(h.contains(">28<"));
    }
}
