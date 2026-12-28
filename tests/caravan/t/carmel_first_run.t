# caravan: a dependency's build requirement (Module::Build::Tiny) is in the snapshot after
# the first install. From Carmel's t/first_run.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'transit build dependencies not installed on the first run' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Apache::LogFormat::Compiler';
EOF

    $app->run_ok("install");
    like $app->snapshot->find("Module::Build::Tiny")->name, qr/^Module-Build-Tiny-[\d.]+$/;
};

done_testing;
