# caravan: PERL_CARMEL_CPANFILE is the carmel alias's --cpanfile, and only the alias reads it.
# An empty one (or "0") is no path: as Carmel tests it for truth, caravan carmel finds the
# project's cpanfile as usual. From Carmel's cpanfile_env_empty test.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install");
for my $value ("", "0") {
    local $ENV{PERL_CARMEL_CPANFILE} = $value;
    $app->run("carmel", "install", "--frozen");
    is $app->exit_code, 0, "caravan carmel install --frozen with PERL_CARMEL_CPANFILE='$value'" or diag $app->stderr;
    $app->run("carmel", "exec", "perl", "-MTry::Tiny", "-e", 'print $Try::Tiny::VERSION');
    is $app->stdout, "0.12", "caravan carmel exec uses the cpanfile";
    ok !$app->dir->child('0.snapshot')->exists && !$app->dir->child('.snapshot')->exists, "no snapshot written for a cpanfile named '$value'";
}

# a file: caravan carmel uses it, the main CLI doesn't read the variable
$app->write_file('cpanfile.dev', "requires 'Try::Tiny', '== 0.11';\n");
{
    local $ENV{PERL_CARMEL_CPANFILE} = "cpanfile.dev";
    $app->run_ok("carmel", "install");
    ok $app->dir->child('cpanfile.dev.snapshot')->exists, "caravan carmel install installs PERL_CARMEL_CPANFILE's cpanfile";
    $app->run("carmel", "exec", "--", "perl", "-MTry::Tiny", "-e", 'print $Try::Tiny::VERSION');
    is $app->stdout, "0.11", "caravan carmel exec uses it";
    $app->run_ok("list");
    like $app->stdout, qr/^Try::Tiny \(0\.12\)$/m, "caravan list ignores PERL_CARMEL_CPANFILE";
}

done_testing;
