# bead: an empty PERL_CARMEL_CPANFILE (or "0") is no path: as Carmel tests it for truth, bead
# finds the project's cpanfile as usual. From Carmel's cpanfile_env_empty test.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install");
for my $value ("", "0") {
    local $ENV{PERL_CARMEL_CPANFILE} = $value;
    $app->run("list");
    is $app->exit_code, 0, "bead list with PERL_CARMEL_CPANFILE='$value'" or diag $app->stderr;
    like $app->stdout, qr/^Try::Tiny \(0\.12\)$/m, "lists the cpanfile's modules";
    $app->run("install", "--frozen");
    is $app->exit_code, 0, "bead install --frozen with PERL_CARMEL_CPANFILE='$value'" or diag $app->stderr;
    ok !$app->dir->child('0.snapshot')->exists && !$app->dir->child('.snapshot')->exists, "no snapshot written for a cpanfile named '$value'";
}

done_testing;
