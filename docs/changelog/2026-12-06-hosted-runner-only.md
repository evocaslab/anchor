# ci/hosted-runner-only: the workflows run on GitHub-hosted runners only

- `check.yml` and `release.yml` say `runs-on: ubuntu-latest`. The repo variable `RUNNER` is no longer read, so setting
  it cannot send a pull request from a fork to a self-hosted runner.
