# `carmel package` writes vendor/cache in the working directory, as Carmel does, when the
# cpanfile is elsewhere (PERL_CARMEL_CPANFILE)
use strict;
use Test::More;
use Bead::Test::CLI 'carmel';

my $app = cli();
$app->write_cpanfile("requires 'Class::Tiny';\n");
$app->run_ok("install");
$app->dir->child('x')->mkpath;

{
    local $ENV{PERL_CARMEL_CPANFILE} = $app->dir->child('cpanfile')->stringify;
    $app->run_in_dir('x' => 'package');
}
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('x/vendor/cache/modules/02packages.details.txt.gz')->exists, "in the working directory";
ok !$app->dir->child('vendor')->exists, "not next to the cpanfile";
like $app->stdout, qr/^---> Complete! \d+ distributions are packaged in vendor\/cache$/m, "Carmel's last line";

done_testing;
