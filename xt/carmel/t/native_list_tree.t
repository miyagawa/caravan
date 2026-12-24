# bead: native list, tree, tree --invert and show (PER-78)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
$app->write_cpanfile("requires 'HTTP::Tiny', '0.070';\nrequires 'URI', '1.60';\nrequires 'Cookie::Baker', '0.14';\n");

$app->cmd_ok($bead, "install");

$app->cmd_ok($bead, "list");
like $app->stdout, qr/^Cookie::Baker \(0\.14\)$/m;
like $app->stdout, qr/^URI \([\d.]+\)$/m;

$app->cmd_ok($bead, "tree", "Cookie::Baker");
like $app->stdout, qr/\ACookie::Baker \(0\.14\)\n/, "starts at Cookie::Baker";
like $app->stdout, qr/^ URI /m, "with what it requires";
unlike $app->stdout, qr/HTTP::Tiny/, "and nothing else";

$app->cmd_ok($bead, "tree", "--invert", "URI");
like $app->stdout, qr/\AURI \([\d.]+\)\n/, "--invert starts at the module";
like $app->stdout, qr/^ the cpanfile \(requires URI >= 1\.60\)$/m, "the cpanfile asks for it";
like $app->stdout, qr/^ Cookie::Baker \(0\.14\) \(requires URI::Escape\)$/m, "and Cookie::Baker does";

$app->cmd_ok($bead, "show", "URI");
like $app->stdout, qr/^URI \([\d.]+\) in \S+URI-[\d.]+$/m;

$app->cmd($bead, "tree", "--invert", "No::Such::Module");
isnt $app->exit_code, 0;
like $app->stderr, qr/Can't find a module named 'No::Such::Module'/;

done_testing;
