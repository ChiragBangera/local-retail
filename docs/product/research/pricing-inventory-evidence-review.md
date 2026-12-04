# Evidence Review for Pricing, Promotions, Forecasting, and Inventory Decisions

| Field | Value |
| --- | --- |
| Status | Living research and algorithm-governance note |
| Version | 0.2 |
| Reviewed | 2026-07-16 |
| Initial domain | Indian apparel/readymade retail |
| Decision owner | Product manager |

## 1. Why this document exists

The discount and stock engines can affect a shopkeeper's family income and cash.
They must not earn trust through polished language, an `AI` label, or results
copied from a large foreign retailer. Trust must come from transparent rules,
reproducible tests, honest uncertainty, local evidence, human control, and the
ability to inspect and reverse a recommendation.

This review translates published research into product constraints. It does not
claim that a paper's result will transfer directly to a small rural/town apparel
store. Every learned method must prove its value on the target shop's own history
before it can appear as routine advice.

## 2. Evidence standard

Evidence is classified by both study strength and relevance:

- `A - field/deployment`: controlled field experiment or documented production
  deployment with business outcomes.
- `B - broad empirical`: peer-reviewed evaluation across a large real dataset or
  several datasets with out-of-sample testing.
- `C - narrow empirical`: real data from one retailer, sector, or operational
  setting; useful but transferability is limited.
- `D - analytical/simulation`: mathematical or simulation result whose
  assumptions must be checked against the shop.
- `E - exploratory`: preprint, conceptual framework, vendor material, or a result
  that has not yet been independently established.

No single paper decides the implementation. A method also needs:

1. A product-relevant outcome, such as gross profit, stockouts, aging stock, cash
   use, or service, not only a statistical score.
2. A credible comparison with a simple baseline.
3. Time-ordered out-of-sample validation with no future-data leakage.
4. Results at the decision level, especially variant/style/category, not only a
   favorable store-wide average.
5. A transferability assessment for apparel, one store, sparse variants,
   negotiated prices, local events, and incomplete stockout observations.

## 3. Research findings and product implications

### 3.1 Pricing, discounts, and markdowns

| Evidence | Research | Finding used by this product | Product implication | Important limitation |
| --- | --- | --- | --- | --- |
| A/C | [Promotheus: markdown optimization in online fashion](https://arxiv.org/abs/2207.01137) | ASOS describes a rule-based cold-start system and a later elasticity system, with offline validation and controlled online tests before deployment. | Begin with supply/cost rules, collect clean decision data, and treat elasticity as a later maturity stage. | Large online fashion retailer; markdown events are not counter negotiation in a small Indian shop. |
| A/C | [Competition-based dynamic pricing validated with field experiments](https://deepblue.lib.umich.edu/items/04f4ec10-0d6d-4fe0-aee4-018bebda7471) | Observational prices are endogenous; the study used randomized prices and stockout variation before testing a pricing response. | Do not infer causal price sensitivity from ordinary sales correlations. Any elasticity feature needs a causal design or credible natural experiment. | Online retailer and competitor pricing context; not evidence for immediate rural retail deployment. |
| A/C | [Dynamic pricing with deep reinforcement learning](https://arxiv.org/abs/1912.02572) | A large platform reported a controlled field experiment, showing that advanced pricing systems require experimentation and operational safeguards. | Reinforcement-learning or autonomous dynamic pricing is not an MVP method and requires a separate research and ethics decision. | E-commerce scale, traffic, and experimentation capacity are unlike one offline store. |
| C | [Empirical fashion markdown policies](https://doi.org/10.1016/j.jretconser.2017.05.012) | Fashion markdown outcomes depend on timing, depth, product lifecycle, and inventory context. | Store markdown reason, age, lifecycle, stock, price, and outcome separately from customer negotiation. | Results are context-specific and cannot supply universal discount thresholds. |
| C/D | [Apparel markdown optimization with cross-price effects](https://doi.org/10.1016/j.knosys.2017.01.003) | Cross-price effects and initial inventory can affect an apparel markdown decision. | Advanced simulations should eventually consider substitutes and complements; MVP line capacities remain independent and transparent. | Optimization assumptions require local validation; cross-price estimates need much more data than one SKU history. |
| A/C | [Clearance pricing optimization for a fast-fashion retailer](https://doi.org/10.1287/opre.1120.1102) | Zara introduced formal forecasting and optimization with a controlled field experiment before broader clearance deployment. | Planned markdown intelligence needs shadow/manual comparison and a limited campaign pilot before routine advice. | Large multi-store fast-fashion operation; the reported revenue result does not establish local profit impact. |
| D | [Bundling retail products: models and analysis](https://doi.org/10.1016/j.ejor.2005.11.009) | Bundle profitability depends on product costs, demands, bundle cost, and relationships between bundled demand. | User-approved category relationships and positive every-basket economics are mandatory; bundling is not inherently profitable. | Analytical models use demand/valuation assumptions not directly known for this shop. |
| C | [Promotion cannibalization across product variants](https://doi.org/10.1016/j.jretai.2012.01.004) | A promoted item can take sales from related items and from future periods, overstating apparent uplift. | Campaign reports monitor protected/full-price products and post-campaign demand; campaign-period sales are not called incremental by default. | Grocery pack sizes are not apparel styles, but the measurement risk transfers. |
| B/C | [Prices and Promotions in U.S. Retail Markets](https://www.nber.org/papers/w26306) | Price and promotion behavior and estimated response vary across products and retailers; even large datasets may struggle to distinguish local elasticities. | Pool only genuinely comparable products, display uncertainty, and avoid pretending each sparse variant has a precise elasticity. | U.S. grocery chains, not apparel negotiation. |
| C | [Causal machine learning for price elasticity](https://escholarship.org/uc/item/0m04c3k4) | Flexible predictive models do not automatically identify causal price response. | Prediction quality alone cannot authorize a pricing recommendation; record identification assumptions and treatment overlap. | Methodological evidence, not a ready retail policy. |

**Decision:** the MVP discount engine is deterministic arithmetic and constrained
allocation. It protects configured margin and shows consequences. It does not
claim to predict the customer's willingness to pay or the profit-maximizing
discount.

### 3.2 Retail demand forecasting

| Evidence | Research | Finding used by this product | Product implication | Important limitation |
| --- | --- | --- | --- | --- |
| B | [M5 Accuracy competition findings](https://doi.org/10.1016/j.ijforecast.2021.11.013) | Machine-learning ensembles led on a large hierarchical retail dataset, while simple exponential smoothing remained competitive at some lower levels; combinations and explanatory variables helped. | Maintain simple baselines, test global models only when enough related series exist, and evaluate each hierarchy level. | Walmart grocery data and 28-day horizon; performance does not automatically transfer to apparel or small data. |
| B | [M5 Uncertainty competition design and findings](https://doi.org/10.1016/j.ijforecast.2021.10.009) | Retail decisions need quantiles/distributions, not only point forecasts, across a 42,840-series hierarchy. | Show demand ranges and service-risk scenarios; measure interval/quantile calibration. | Competition metrics are not the same as realized shop profit or cash. |
| B | [Product sales probabilistic forecasting and inventory performance](https://doi.org/10.1016/j.ijpe.2021.108237) | Relatively simple empirical uncertainty methods sometimes produced better inventory performance than more computationally intensive alternatives. | Choose by inventory utility and calibration, not model prestige; keep empirical quantile baselines. | Uses M5 product-store series rather than apparel replenishment. |
| B | [Inventory performance of forecasting methods](https://doi.org/10.1016/j.ijforecast.2018.01.004) | Forecast accuracy alone may not select the method with the best inventory cost/service result. | Backtests must simulate reorder decisions and measure holding, shortage, and service outcomes. | Monthly industrial series and modeled costs require local cost assumptions. |
| B/C | [Intermittent demand with obsolescence](https://doi.org/10.1016/j.ijpe.2018.01.026) | Croston-family methods behave differently when demand becomes obsolete; methods should be evaluated on forecast and inventory outcomes. | Identify intermittent/end-of-life products and compare Croston, SBA, TSB, and simple baselines instead of using one method everywhere. | Military and automotive data; apparel lifecycle labels remain essential. |
| B | [Global and local forecasting for groups of time series](https://arxiv.org/abs/2008.00444) | Global models can share information across related series, but local and global performance depends on the collection. | Later models may pool related styles/categories; use time-based local comparison and fall back when pooling harms a group. | General time-series research, not a production recommendation for this shop. |
| B | [Minimum-trace forecast reconciliation](https://robjhyndman.com/publications/mint/) | Reconciliation can make forecasts coherent across a hierarchy while accounting for forecast errors. | Variant, style, category, and store recommendations must add up; compare reconciliation with simple bottom-up totals. | Statistical coherence does not guarantee better inventory decisions. |
| B | [Evaluating predictive count distributions in retail](https://doi.org/10.1016/j.ijforecast.2015.12.004) | Low-count retail series need probabilistic evaluation suited to discrete demand; familiar average-error metrics can mislead. | Include proper probabilistic scores and calibration, especially for sparse variant demand. | Evaluation research; operational costs still need separate simulation. |

**Decision:** forecasting follows a champion-challenger ladder. `Last period`,
seasonal naive, moving average, exponential smoothing, and intermittent-demand
baselines stay available even after advanced models are added.

### 3.3 Stockouts, replenishment, and vendor decisions

| Evidence | Research | Finding used by this product | Product implication | Important limitation |
| --- | --- | --- | --- | --- |
| D | [Confidence intervals for data-driven inventory policies with demand censoring](https://doi.org/10.1287/opre.2019.1883) | Historical sales may be censored by unavailable stock, and an intuitive pre-correction can produce inconsistent policy estimates. | Preserve stockout intervals and validate a censoring method rather than blindly treating sales as demand or applying an untested correction. | The main validation is computational/simulated and assumes a formal inventory policy. |
| C | [Fashion new-product demand with censored stockout data](https://doi.org/10.1016/j.eswa.2024.125313) | New fashion products combine cold-start uncertainty with sales censored by availability. | Use comparable-product attributes and ranges for initial buys; retain stockout evidence. | European fashion-retailer case study; one study cannot establish the best method for this store. |
| C/D | [Demand forecasting under lost-sales stock policies](https://doi.org/10.1016/j.ijforecast.2023.09.004) | Forecasting and stock policy interact when unmet demand is unobserved; the paper evaluates a censored model with simulation and a real-data case. | Validate forecasting inside the intended replenishment policy and report sensitivity to lost-demand assumptions. | The proposed model is not an accepted universal solution and local substitution/lost sales remain unobserved. |
| C | [Ordering behavior in retail stores and automated replenishment](https://doi.org/10.1287/mnsc.1090.1141) | Store managers changed automated advice using operational information such as pack size, shelf space, variety, uncertainty, and handling workload; their behavior could improve the system. | Recommendations remain editable; collect structured override reasons and test whether owner adjustments add value. | Supermarket chain with five stores, not apparel. |
| A/C | [Profit implications of judgmental forecast adjustments](https://doi.org/10.1287/mnsc.2024.06321) | A large field experiment at a spare-parts retailer found that informed human adjustments improved average profitability, with effects varying by SKU margin, lifecycle, and supplier size. | Human knowledge is a product input. Compare accepted and overridden recommendations by lifecycle, margin, and vendor context. | Spare parts and merchant organization differ from a family apparel store. |
| C/D | [Safety stock with demand and lead-time information](https://doi.org/10.1080/00207540902795299) | Lead-time uncertainty and demand uncertainty both affect safety stock. | Store promised and actual lead times; do not calculate safety stock from demand variance alone. | Formula assumptions may fail for sparse or changing vendors. |
| D | [Multiobjective supplier selection](https://hmc.ox.ac.uk/publication/439064/scopus) | Supplier choice is a multiobjective problem involving cost, quality, delivery, and flexibility. | Use an explainable scenario/score and constraints, not lowest price alone. | Generic supplier-selection setting; weights are owner decisions, not learned facts. |
| C | [Shelf display inventory and demand](https://doi.org/10.1111/poms.12713) | Available/displayed inventory can itself influence observed sales. | Treat low-display and stockout periods cautiously and allow owner context in apparel presentation decisions. | Retail setting and effects may differ by category/store format. |

**Decision:** the system recommends draft purchase plans only. It never posts an
order, vendor bill, stock movement, payable, or payment from a forecast.

### 3.4 Trust, documentation, and human control

| Evidence | Research/standard | Finding used by this product | Product implication |
| --- | --- | --- | --- |
| Standard | [NIST AI Risk Management Framework 1.0](https://doi.org/10.6028/NIST.AI.100-1) | Trustworthy systems require ongoing governance, mapping of context and risk, measurement, and management rather than a one-time accuracy test. | Maintain an algorithm registry, assigned owner, monitoring, incident handling, and retirement/rollback path. |
| Framework | [Model Cards for Model Reporting](https://doi.org/10.1145/3287560.3287596) | Intended use, limitations, evaluation context, and performance should be documented with the model. | Every learned model and consequential optimization gets a local algorithm card, even if it runs only on-device. |
| C | [Integrating human judgment into statistical demand forecasting](https://doi.org/10.1016/j.ijpe.2017.05.016) | A publishing-company study found that the way judgment is integrated matters; unrestricted adjustments do not add value uniformly. | Record override reason and outcome; measure forecast value added instead of rewarding either human or algorithm by default. |

## 4. Algorithm registry and allowed maturity

| Capability | Initial method | Earliest allowed state | Evidence required to advance | Autonomy |
| --- | --- | --- | --- | --- |
| Product target/floor/break-even | Fixed-precision tax-exclusive cost and margin arithmetic | MVP production | Formula review, boundary tests, CA review of tax treatment, golden examples | Advisory only |
| Mixed-bill discount allocation | Deterministic constrained allocation within line/bill floors | MVP production after shadow fixtures | Feasibility proof, reconciliation, rounding/GST tests, explanation tests | Seller selects |
| Public combo/multi-buy safety | Owner eligibility matrix plus deterministic every-combination floor proof | Phase 3 production | Worst-basket proof, stacking/return/GST tests, test bill, owner approval | Scheduled rule only |
| Rule-based sale/clearance candidates | Stock age, lifecycle, excess stock, margin headroom, and protected-stock rules | Phase 3 advisory | Receipt-age quality, scenario review, campaign reconciliation | Owner activates |
| Learned promotion/markdown response | Promotion-lifecycle forecast with substitution/cannibalization uncertainty | Phase 4 research/pilot | Local shadow campaign, credible baseline/identification, limited pilot | Advisory only |
| Discount budget/watch | Accounting aggregation from finalized documents and reversals | MVP/Phase 2 | Ledger reconciliation and financial-year report tests | Informational |
| Low-stock alert | Owner-set minimum/reorder quantity | Phase 2 production | Stock-ledger integrity and owner usability | Advisory only |
| Vendor comparison | Visible weighted factors and hard constraints | Phase 2 production | Data completeness, sensitivity display, owner approval | Owner selects |
| Baseline demand forecast | Naive, seasonal naive, moving average, ETS, intermittent baselines | Phase 3 shadow first | Rolling backtest and inventory simulation versus current rule | Advisory only |
| Probabilistic/hierarchical forecast | Empirical quantiles, reconciliation, then selected global models | Phase 3/4 shadow first | Calibration and utility improvement at relevant hierarchy levels | Advisory only |
| Size/color curve | Comparable-style empirical distribution with smoothing | Phase 3 shadow first | Cold-start backtest and owner review by apparel category | Owner adjusts |
| Reorder/working-capital allocation | Constrained scenario optimization over approved forecasts | Phase 3/4 shadow first | Utility simulation, budget/MOQ tests, stress tests, limited pilot | Draft plan only |
| Price elasticity | Causally identified group-level response with uncertainty | Phase 4 research only | Sufficient variation/overlap, identification review, temporal validation, controlled pilot | Advisory only |
| Time-phased markdown | Lifecycle optimization with explicit assumptions | Phase 4 research/pilot | Local shadow season, baseline comparison, owner-approved limited category | Owner activates |
| Reinforcement-learning/dynamic price | None | Not approved | Separate PRD, ethics review, experimental design, strong local evidence | Prohibited by default |
| Automatic purchasing/payment | None | Not approved | Separate product-manager decision and risk review | Prohibited |

## 5. Promotion gates

Every consequential algorithm moves through named states. A strong external paper
cannot skip a state.

### Gate 0: Defined

- Intended decision, user, horizon, inputs, outputs, and non-goals are documented.
- Harmful failure modes and a simple fallback are identified.
- The business metric and baseline are chosen before results are inspected.

### Gate 1: Data ready

- Stock, prices, costs, returns, discounts, closures, stockouts, vendor events,
  and lifecycle labels pass completeness and reconciliation checks.
- Known corrections remain auditable; finalized history is not rewritten to
  improve a model score.
- The app reports sample size and missing/censored observations.

### Gate 2: Offline validated

- Evaluation uses rolling-origin, time-ordered splits matching the decision
  horizon and vendor lead time.
- The candidate is compared with the current owner rule and simple statistical
  baselines.
- Metrics are calculated at variant, style, category, and total levels where
  applicable; poor subgroups are not hidden by an average.
- Forecasts are tested for bias and uncertainty calibration.
- Replenishment candidates are tested in a stock-policy simulation with holding,
  shortage, markdown, cash, and service outcomes.
- Pricing candidates are tested for margin, inventory, and customer-impact risk;
  observational correlation is never presented as causal response.

### Gate 3: Shadow mode

- Recommendations are generated and stored but do not influence the normal UI
  decision by default.
- The system records what the owner actually did and the later outcome.
- Shadow results cover normal, festival, sale, stockout, and lifecycle periods as
  available; insufficient coverage extends shadow mode.

### Gate 4: Limited advisory pilot

- The product manager approves a narrow category, user, and time period.
- The UI identifies the advice as a pilot, shows reasons and uncertainty, and
  preserves the existing workflow.
- Owner/cashier can ignore or adjust it without friction and record a reason.
- Stop rules cover margin damage, unexpected discount growth, excess ordering,
  stockouts, poor calibration, user confusion, or corrupted data.

### Gate 5: Routine advisory

- The candidate improves a predeclared business outcome without unacceptable
  harm to service, cash, margin, or usability.
- Results are stable across more than one evaluation window and relevant product
  groups.
- An algorithm card, version, rollback, monitoring schedule, and owner-facing
  explanation are complete.
- Routine status remains advisory. Any move toward automatic action requires a
  separate product decision and risk review.

### Gate 6: Monitor, rollback, or retire

- Track input drift, forecast bias, calibration, business utility, acceptance,
  overrides, and exceptions by version.
- Automatically fall back to the last approved simple method when required data
  is stale, sparse, corrupted, or outside the model's intended use.
- Keep recommendation snapshots so an old bill/order decision remains
  explainable after a model changes.
- Retire models that no longer beat the baseline or whose assumptions no longer
  match the shop.

## 6. Validation protocol

### 6.1 Time and leakage rules

- A decision dated `t` may use only information available at `t`.
- Vendor receipts, returns, stock corrections, and final outcomes arriving later
  cannot leak into the historical feature snapshot.
- Random train/test splits are not accepted for time-dependent sales decisions.
- Evaluation windows must cover the forecast/order horizon; one-day accuracy is
  not evidence for a 30-day purchasing decision.

### 6.2 Baselines

At minimum compare against:

- Owner's current manual decision or configured min/max rule.
- No-discount/normal-price policy where relevant.
- Last-period and seasonal-naive demand.
- Recent average or exponential-smoothing demand.
- Static reorder point/minimum stock.
- Current preferred vendor or lowest-landed-cost choice.

The advanced method is not promoted merely because it beats one weak baseline.

### 6.3 Metrics that matter

Pricing and discounts:

- Net sales, gross profit, contribution estimate, gross margin, units/bills.
- Discount amount and rate, annual/category budget pace, below-floor overrides.
- Sell-through, inventory age, return/cancellation rate, and later markdown.
- Distribution of outcomes, not only averages; especially low-margin products
  and high-discount bills.

Forecasting and stock:

- Bias and scaled point error by hierarchy and lifecycle.
- Quantile loss and empirical prediction-interval coverage.
- Stockout days, fill/service rate, estimated lost demand, and unmet size demand.
- Ending inventory, aging/dead stock, markdown value, inventory value, and turn.
- Realized gross profit/GMROI, purchase cash used, payable timing, and vendor
  performance.

Human-system collaboration:

- Recommendation accepted, edited, or rejected and the reason.
- Outcome of accepted versus overridden recommendations on comparable cases.
- Time to decide, confusion/errors, and owner confidence in the explanation.
- Forecast value added by each adjustment stage, while controlling for selection
  bias where practical.

### 6.4 Uncertainty and stress tests

- Display a range or scenarios when uncertainty affects the decision.
- Check whether stated intervals achieve their intended coverage out of sample.
- Stress sudden cost increase, delayed vendor, stock corruption, festival spike,
  post-promotion dip, return wave, end-of-season collapse, and a new product with
  no close analog.
- Show sensitivity to uncertain lost-sales, carrying-cost, margin-floor, and
  service-level assumptions.

## 7. Algorithm card template

Each registered algorithm/model stores:

- Name, version, owner, status, creation date, and approval date.
- Intended use, excluded use, decision horizon, and affected users.
- Input fields, source tables, data window, sample size, missingness, and known
  censoring.
- Method, objective, constraints, baseline, and reason for complexity.
- Training/backtest windows and prevention of future-data leakage.
- Statistical metrics, business utility, calibration, subgroup results, and
  uncertainty.
- Known limitations, transferability risks, ethical/customer impact, and failure
  modes.
- User explanation, override path, fallback, stop rules, and rollback version.
- Monitoring cadence, drift/retirement thresholds, and change history.

The app may present a short plain-language version while retaining the complete
local technical record for audit and product review.

## 8. Local-first research data rules

- Raw business data, derived features, forecasts, algorithm cards, and outcomes
  stay in the user's local SQLite database by default.
- External model training, hosted analytics, telemetry, or shared benchmarking
  is opt-in and requires a separate privacy design and explicit consent.
- Research exports are de-identified, user-initiated, previewable, and removable.
- Synthetic/sample data is used for development until the product manager
  deliberately introduces suitable local test history.
- A backup includes algorithm versions and recommendation snapshots needed to
  reproduce past decisions.

## 9. What the product may and may not say

Allowed after the appropriate gate:

- `This price preserves your configured 12% routine margin based on the recorded
  cost.`
- `This range was accurate 81% of the time in the last six rolling tests.`
- `The simple moving average performed better for this product, so it is being
  used.`
- `You ordered differently in similar cases and those adjustments reduced
  stockouts; here is why the system learned from them.`

Not allowed without substantially stronger evidence:

- `This is the optimal discount.`
- `Demand will be 12 units.`
- `This recommendation guarantees profit.`
- `Customers will buy more if you discount 8%.`
- `AI knows the best vendor.`

## 10. Product decisions from this review

1. Build deterministic cost/margin safety and accounting truth before learned
   pricing.
2. Keep forecasting and optimization advisory, versioned, explainable, and
   reversible.
3. Evaluate decisions by shop economics and service, not forecast accuracy alone.
4. Preserve stockouts, discounts, lifecycle, returns, closures, and human
   overrides as first-class data.
5. Use simple methods as permanent challengers, not temporary scaffolding.
6. Require local shadow evidence because external retail results do not prove
   value for this store.
7. Treat the parents' practical knowledge as signal to measure and learn from.
8. Do not approve reinforcement-learning pricing, individualized willingness-to-
   pay pricing, or automatic purchasing in the current roadmap.

## 11. Open research questions

- Which categories are core replenishable goods versus finite-season fashion?
- How are lost sales and missing sizes noticed today, and can recording them be
  made quick enough for normal shop work?
- What decision horizon matches real vendor lead times and ordering cadence?
- What carrying-cost and markdown-cost assumptions are credible for the shop?
- Which products are true substitutes or complements in local customer behavior?
- Is there enough repeated, comparable price variation to estimate any causal
  response without unsafe experimentation?
- Which owner overrides contain repeatable information, and which are one-off
  relationship or cash decisions?
- What minimum evidence period covers relevant festivals and apparel seasons?

These remain research questions. They must not be converted into hidden default
assumptions by engineering.
