# An empty PERL_CARMEL_CPANFILE (or "0") is no path: Carmel tests it for truth and finds
# the project's cpanfile as usual
use strict;
use Test::More;
use Bead::Test::CLI 'carmel';

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install");

for my $value ("", "0") {
    local $ENV{PERL_CARMEL_CPANFILE} = $value;
    $app->run("list");
    is $app->exit_code, 0, "carmel list with PERL_CARMEL_CPANFILE='$value'" or diag $app->stderr;
    like $app->stdout, qr/^Try::Tiny \(0\.12\)/m, "lists the cpanfile's modules";
}

done_testing;
