# caravan: `caravan exec -- CMD` runs CMD with the project's perl and modules. From Carmel's
# t/exec_dash.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan exec -- perl -V' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Module::CPANfile';
EOF

    $app->run_ok("install");
    $app->run_ok("exec", "--", "perl -V");

    like $app->stdout, qr/perl5/ or diag $app->stderr;

    # and the project's modules load: Module::CPANfile from its build
    $app->run_ok("exec", "--", "perl", "-MModule::CPANfile", "-e", 'print $INC{"Module/CPANfile.pm"}');
    like $app->stdout, qr{/Module-CPANfile-[^/]+/blib/lib/Module/CPANfile\.pm$}, "exec loads Module::CPANfile from its build";
};

done_testing;
