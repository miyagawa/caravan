# bead: bead list, tree, tree --invert and show (PER-78)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();
$app->write_cpanfile("requires 'HTTP::Tiny', '0.070';\nrequires 'URI', '1.60';\nrequires 'Cookie::Baker', '0.14';\n");

$app->cmd_ok($bead, "install");

$app->cmd_ok($bead, "list");
like $app->stdout, qr/^Cookie::Baker \(0\.14\)$/m;
like $app->stdout, qr/^URI \([\d.]+\)$/m;

# the cpanfile's requirements are the top level, though Cookie::Baker needs URI too
$app->cmd_ok($bead, "tree");
like $app->stdout, qr/^URI \([\d.]+\)$/m, "a requirement of the cpanfile's at the top";
unlike $app->stdout, qr/^ URI /m, "and not again under another";
like $app->stdout, qr/^ Module::Build::Tiny \([\d.]+\) \[configure\]$/m, "a requirement for configure is marked";
my @tree = $app->stdout =~ /^(\S.*|\s+\S.*)$/mg;
$app->cmd_ok($bead, "list");
is scalar(@tree), scalar(split /\n/, $app->stdout), "every dist once, as bead list has them";

$app->cmd_ok($bead, "tree", "Cookie::Baker");
like $app->stdout, qr/\ACookie::Baker \(0\.14\)\n/, "starts at Cookie::Baker";
like $app->stdout, qr/^ URI /m, "with what it requires";
unlike $app->stdout, qr/HTTP::Tiny/, "and nothing else";

$app->cmd_ok($bead, "tree", "--invert", "URI");
like $app->stdout, qr/\AURI \([\d.]+\)\n/, "--invert starts at the module";
like $app->stdout, qr/^ the cpanfile \(requires URI >= 1\.60\)$/m, "the cpanfile asks for it";
like $app->stdout, qr/^ Cookie::Baker \(0\.14\) \(requires URI::Escape\)$/m, "and Cookie::Baker does";

# Carmel's tree takes no arguments: the whole tree, whatever is given
$app->run_ok("install");
$app->run_ok("tree");
my $whole = $app->stdout;
for my $args (["Cookie::Baker"], ["--invert", "URI"], ["-i", "URI"]) {
    $app->run_ok("tree", @$args);
    is $app->stdout, $whole, "carmel tree @$args prints the whole tree";
}

$app->cmd_ok($bead, "show", "URI");
like $app->stdout, qr/^URI \([\d.]+\) in \S+URI-[\d.]+$/m;

$app->cmd($bead, "tree", "--invert", "No::Such::Module");
isnt $app->exit_code, 0;
like $app->stderr, qr/^error: can't find a module named 'No::Such::Module' in the cpanfile dependencies$/m, "in the main CLI's style: lower case, no full stop";
$app->cmd($bead, "show", "No::Such::Module");
like $app->stderr, qr/^error: can't find a module named 'No::Such::Module' in the cpanfile dependencies$/m, "bead show too";

done_testing;
