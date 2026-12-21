---
name: mlops-workflow
description: Machine learning operations: training pipelines, model evaluation, deployment, and monitoring
allowed-tools: ["Read", "Write", "Bash", "Glob"]
---

Manage the full ML model lifecycle from training to production monitoring.

## Training pipeline
1. **Data validation**: check for drift from training distribution before each run
2. **Feature engineering**: document every transformation; version feature code
3. **Training**: log hyperparameters, random seed, dataset version
4. **Evaluation**: held-out test set only; report full metric suite (not just accuracy)
5. **Experiment tracking**: use MLflow / W&B / TensorBoard; every run reproducible

## Model evaluation
- Confusion matrix + classification report for classification tasks
- Error analysis: look at the worst 10% of predictions
- Fairness: check performance across demographic groups / data slices
- Calibration: are confidence scores meaningful?
- Latency: p50 / p95 / p99 inference time under expected load

## Model registry
- Semantic versioning: major.minor.patch
- Promote: dev → staging → production (requires human approval for prod)
- Store: model weights, config, training data hash, evaluation report

## Deployment
- Containerise: one Dockerfile per model service
- Health check endpoint: /health returning model version + status
- Canary rollout: 5% → 20% → 100% with automatic rollback on metric drop
- Blue/green deployment for zero-downtime updates

## Production monitoring
- Data drift: compare incoming features to training distribution (PSI / KL divergence)
- Concept drift: monitor prediction distribution over time
- Business metrics: tie model outputs to downstream KPIs
- Alert on: error rate spike, latency p99 > SLA, accuracy drop > 2%

## Retraining triggers
- Scheduled (weekly/monthly)
- Drift threshold exceeded
- Accuracy on labelled production sample drops below threshold
