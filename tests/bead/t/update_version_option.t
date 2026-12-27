# bead: the main CLI's project commands refuse --version as an unknown option, rather
# than print Carmel's version line and exit 0
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
$app->write_cpanfile("# nothing\n");
$app->cmd_ok($bead, "install");

for my $cmd (["update", "--version"], ["update", "--version", "Some::Module"], ["diff", "--version"], ["test-deps", "--version"]) {
    $app->cmd($bead, @$cmd);
    unlike $app->stdout, qr/Carmel version/, "bead @$cmd doesn't print Carmel's version";
    isnt $app->exit_code, 0, "bead @$cmd fails" or diag $app->stdout, $app->stderr;
}

done_testing;
