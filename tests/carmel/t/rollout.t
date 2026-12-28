use strict;
use Test::More;
use Caravan::Test::CLI 'carmel';

subtest 'carmel rollout' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Module::CPANfile';
EOF

    $app->run_ok("install");
    # caravan: carmel rollout is caravan install --frozen --local --with-test --with-develop
    $app->run_ok("rollout");
    like $app->stderr, qr/^Copied \d+ dists? into \S+\/local$/m;

    # Carmel's `rollout -v` printed each file it installed; caravan install -v doesn't, and
    # that isn't checked here

    ok $app->path("local/lib/perl5/Module/CPANfile.pm")->exists;
    ok $app->path("local/bin/cpanfile-dump")->exists;
    ok glob($app->dir . "/local/lib/perl5/*/.meta/Module-CPANfile-*/install.json"), "with install records, as caravan install --local writes them";

    # carmel env isn't kept: caravan exec -- env
    $app->run_ok("exec", "env");
    my $dir = $app->dir->absolute;
    like $app->stdout, qr!PATH=.*$dir/local/bin:!;

    $app->run_ok("exec", "perl", "-V");
    like $app->stdout, qr!$dir/local/lib/perl5!;
    unlike $app->stdout, qr/::FastINC/;
};

done_testing;
