# `carton bundle` writes vendor/cache next to the install path, as Carton::Environment
# places it: with PERL_CARTON_PATH elsewhere, there, and `carton install --cached` reads
# it from there. It ends with Carton's line, naming the directory.
use strict;
use Test::More;
use Path::Tiny ();
use Bead::Test::CLI 'carton';

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install");
$app->run_ok("bundle");
my $here = $app->dir->child("vendor/cache");
ok -f $here->child("authors/id/D/DO/DOY/Try-Tiny-0.12.tar.gz"), "by default, next to local/";
like $app->stdout, qr{^Complete! Modules were bundled into \S*/vendor/cache$}m, "Carton's last line";
unlike $app->stdout . $app->stderr, qr/packaged in|^Copying /m, "not Carmel's";
$here->parent->remove_tree;

my $other = Path::Tiny->tempdir;
{
    local $ENV{PERL_CARTON_PATH} = "$other/deps/local";
    $app->run_ok("install");
    $app->run_ok("bundle");
    my $cache = $other->child("deps/vendor/cache");
    ok -f $cache->child("authors/id/D/DO/DOY/Try-Tiny-0.12.tar.gz"), "PERL_CARTON_PATH: next to that path";
    ok !-e $app->dir->child("vendor"), "and not next to the cpanfile";
    like $app->stdout, qr{^Complete! Modules were bundled into \Q$cache\E$}m, "which the last line names";

    $other->child("deps/local")->remove_tree({ safe => 0 });
    $app->run("install", "--cached");
    is $app->exit_code, 0, "install --cached reads it there" or diag $app->stderr;
    ok -f $other->child("deps/local/lib/perl5/Try/Tiny.pm"), "and installs from it";
}

done_testing;
