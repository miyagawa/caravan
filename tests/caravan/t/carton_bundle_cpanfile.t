# caravan: `caravan package --cpanfile FILE` packages that cpanfile's dists (Carton #286:
# `carton bundle` ignored --cpanfile), and `caravan install --cached --cpanfile FILE` installs
# them from vendor/cache. Ported from Carton's bundle_cpanfile.t (PER-80); its
# `install --cached --path` half (Carton #162) goes: the main CLI has one local/.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
$app->write_file('cpanfile.foo', "requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install", "--cpanfile", "cpanfile.foo");
ok -e $app->dir->child("cpanfile.foo.snapshot"), "the snapshot is cpanfile.foo's";
$app->run("package", "--cpanfile", "cpanfile.foo");
is $app->exit_code, 0, "package succeeds" or diag $app->stderr;
ok -f $app->dir->child("vendor/cache/authors/id/D/DO/DOY/Try-Tiny-0.12.tar.gz"), "the cpanfile.foo dist is packaged";

# and installs from there
$app->run("install", "--cached", "--frozen", "--local", "--cpanfile", "cpanfile.foo");
is $app->exit_code, 0, "install --cached --cpanfile succeeds" or diag $app->stderr;
ok -e $app->dir->child("local/lib/perl5/Try/Tiny.pm"), "installed into local/";
$app->run("exec", "--cpanfile", "cpanfile.foo", "perl", "-MTry::Tiny", "-e", 'print Try::Tiny->VERSION');
is $app->stdout, "0.12", "exec loads Try::Tiny 0.12" or diag $app->stderr;

done_testing;
