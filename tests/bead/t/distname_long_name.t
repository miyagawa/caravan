# bead: an archive name of any length is read without running out of stack. A name of
# 150,000 `a_` (from a hostile index or snapshot) made `bead debug distname` abort with a
# stack overflow, as reading the same pathname in a cpanfile.snapshot did.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);

my $path = "A/AB/ABC/" . ("a_" x 150_000) . "-1.0.tar.gz";
$app->write_file('paths', "$path\nM/MI/MIYAGAWA/Plack-1.0047.tar.gz\n");
$app->cmd("sh", "-c", qq{"$bead" debug distname < paths});
is $app->exit_code, 0, "debug distname exits 0" or diag substr($app->stderr, 0, 300);
like $app->stdout, qr/^M\/MI\/MIYAGAWA\/Plack-1\.0047\.tar\.gz\tMIYAGAWA\t.*\tPlack\t1\.0047$/m, "and goes on to the next path";

$app->write_file('big.snapshot', "# carton snapshot format: version 1.0\nDISTRIBUTIONS\n  Foo-1.0\n    pathname: $path\n    provides:\n      Foo 1.0\n    requirements:\n");
$app->cmd($bead, "debug", "snapshot", "big.snapshot");
ok $app->exit_code == 0 || $app->exit_code == 1, "debug snapshot reads it or refuses it, without a crash (exit " . $app->exit_code . ")" or diag substr($app->stderr, 0, 300);

done_testing;
