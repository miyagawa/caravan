# caravan: `caravan package` saves the project's CPAN archives under vendor/cache/authors/id,
# a release added by version or by a CPAN archive URL alike. From cpanminus's
# xt/save_dists.t (`cpanm --save-dists DIR`).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

for my $case (
    ["Try::Tiny\@0.20", "D/DO/DOY/Try-Tiny-0.20.tar.gz"],
    ["Try::Tiny\@http://www.cpan.org/authors/id/D/DO/DOY/Try-Tiny-0.21.tar.gz", "D/DO/DOY/Try-Tiny-0.21.tar.gz"],
) {
    my ($target, $path) = @$case;
    my $app = cli();
    $app->run("add", $target);
    is $app->exit_code, 0, "caravan add $target" or diag $app->stderr;
    $app->run("package");
    is $app->exit_code, 0, "caravan package" or diag $app->stderr;
    my $saved = $app->dir->child("vendor/cache/authors/id/$path");
    ok -s $saved, "$path is saved";
    $app->cmd("gzip", "-dc", $app->dir->child("vendor/cache/modules/02packages.details.txt.gz"));
    like $app->stdout, qr{^Try::Tiny\s+\S+\s+\Q$path\E$}m, "and indexed";
}

done_testing;
