# `carton install --deployment` with a module the snapshot doesn't pin fails without
# naming --frozen, which is no option of Carton's
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install");
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\nrequires 'Class::Tiny', '== 1.003';\n");
$app->clean_local;

$app->run("install", "--deployment");
isnt $app->exit_code, 0, "install --deployment fails: Class::Tiny isn't in the snapshot";
unlike $app->stdout . $app->stderr, qr/--frozen/, "the error doesn't name --frozen";
like $app->stderr, qr/can't be installed with --deployment/, "it names --deployment";

# only the option is renamed: a path that has --frozen in it is shown as it is
my $dir = $app->dir->child("--frozen");
$dir->mkpath;
$dir->child("cpanfile")->spew("requires 'Try::Tiny', '== 0.12';\n");
{
    local $ENV{PERL_CARTON_CPANFILE} = "$dir/cpanfile";
    $app->run("install", "--deployment");
}
isnt $app->exit_code, 0, "no snapshot next to that cpanfile";
like $app->stdout . $app->stderr, qr{\Q$dir\E|--deployment requires cpanfile\.snapshot}, "the message is Carton's";
unlike $app->stdout . $app->stderr, qr{/--deployment/}, "and the path isn't rewritten";

done_testing;
